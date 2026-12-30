#![forbid(unsafe_code)]

pub mod disk;
pub mod fs_output;
pub mod media;
pub mod route1_nm3u8dl;
pub mod route2_ytdlp;
pub mod routing;
pub mod stream_runner;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use damla_shared::{
    Database, DbError, DownloadHistoryEntry, DownloadJob, DownloadRoute, DownloadStatus,
    EnqueueRequest, JobExecutionContext, MediaFormat, MonotonicProgressTracker, ProgressUpdate,
    UserErrorCode, user_friendly_message,
};
use thiserror::Error;
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use crate::engine::disk::{
    DiskSpaceChecker, DiskSpaceError, MIN_FREE_DISK_BYTES, SystemDiskSpaceChecker,
    ensure_sufficient_disk_space,
};
use crate::engine::fs_output::reserve_unique_output_path;
use crate::engine::media::{JobControlSignal, MediaError, ensure_valid_mp3, ensure_valid_mp4};
use crate::engine::route1_nm3u8dl::{Route1Outcome, Route1Params, RouteLiveEvent, execute_route1};
use crate::engine::route2_ytdlp::{Route2Outcome, Route2Params, execute_route2};
use crate::engine::routing::{resolve_route2_fallback_url, select_route};
use crate::logging::AppLogger;
use crate::paths::{AppPaths, PathsError};
use crate::platform_process::ProcessRegistry;
use crate::tools::ToolManager;

/// Aynı anda çalışabilecek en yüksek indirme sayısı (SPEC.md §5.1).
pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;
const PROGRESS_DB_THROTTLE: Duration = Duration::from_millis(250);

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("{0}")]
    UserMessage(&'static str),
    #[error("iş bulunamadı: {0}")]
    JobNotFound(String),
    #[error("iş bu durumda bu eylemi desteklemiyor: {0}")]
    InvalidState(String),
    #[error("veritabanı hatası: {0}")]
    Db(#[from] DbError),
    #[error("dizin hatası: {0}")]
    Paths(#[from] PathsError),
    #[error("dosya sistemi hatası: {0}")]
    Io(#[from] std::io::Error),
}

/// İndirme yaşam döngüsü boyunca yayınlanan olaylar (Faz A3 IPC ve testler için).
#[derive(Debug, Clone)]
pub enum OrchestratorEvent {
    JobUpdated(DownloadJob),
    Progress(ProgressUpdate),
    JobCompleted(DownloadJob),
    JobFailed { job_id: String, message: String },
}

/// Orkestratörün çalıştıracağı harici 4 aracın (`yt-dlp`, `deno`, `N_m3u8DL-RE`, `ffmpeg`, `ffprobe`) yolları.
#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub bin_dir: PathBuf,
    pub yt_dlp: PathBuf,
    pub deno: PathBuf,
    pub nm3u8dl: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl ToolPaths {
    pub fn from_tool_manager(tools: &ToolManager) -> Self {
        Self {
            bin_dir: tools.bin_dir().to_path_buf(),
            yt_dlp: tools.yt_dlp_path(),
            deno: tools.deno_path(),
            nm3u8dl: tools.nm3u8dl_path(),
            ffmpeg: tools.ffmpeg_path(),
            ffprobe: tools.ffprobe_path(),
        }
    }
}

struct RunningJobHandle {
    control_tx: watch::Sender<JobControlSignal>,
    /// İşçi bitiminde `true` değerine geçer; `watch` son durumu sakladığı için
    /// `Notify::notify_waiters()` benzeri kayıp uyandırma (lost-wakeup deadlock) riski yoktur.
    done_rx: watch::Receiver<bool>,
}

#[derive(Default)]
struct QueueState {
    running: HashMap<String, RunningJobHandle>,
}

/// İşçi görevinden normal çıkışta veya olası bir panic durumunda eşzamanlılık slotunu
/// ve bekleyen çağrıları (`pause_job` / `cancel_job` / `remove_job`) mutlaka serbest bırakır.
struct WorkerSlotGuard {
    queue_state: Arc<Mutex<QueueState>>,
    job_id: String,
    done_tx: watch::Sender<bool>,
}

impl Drop for WorkerSlotGuard {
    fn drop(&mut self) {
        {
            let mut guard = self.queue_state.lock().unwrap_or_else(|e| e.into_inner());
            guard.running.remove(&self.job_id);
        }
        let _ = self.done_tx.send(true);
    }
}

/// Kuyruk yönetimi, Rota 1 / Rota 2 yönlendirme, sessiz kurtarma ve ortak çıkış
/// doğrulamasını yürüten ince indirme orkestratörü.
#[derive(Clone)]
pub struct DownloadOrchestrator {
    db: Database,
    paths: AppPaths,
    processes: ProcessRegistry,
    tool_paths: ToolPaths,
    disk_checker: Arc<dyn DiskSpaceChecker>,
    logger: AppLogger,
    max_concurrent: usize,
    min_free_disk_bytes: u64,
    events_tx: broadcast::Sender<OrchestratorEvent>,
    queue_state: Arc<Mutex<QueueState>>,
    shutting_down: Arc<AtomicBool>,
}

impl DownloadOrchestrator {
    pub fn new(
        db: Database,
        paths: AppPaths,
        processes: ProcessRegistry,
        tools: &ToolManager,
        logger: AppLogger,
    ) -> Self {
        Self::with_dependencies(
            db,
            paths,
            processes,
            ToolPaths::from_tool_manager(tools),
            Arc::new(SystemDiskSpaceChecker),
            logger,
            MAX_CONCURRENT_DOWNLOADS,
            MIN_FREE_DISK_BYTES,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_dependencies(
        db: Database,
        paths: AppPaths,
        processes: ProcessRegistry,
        tool_paths: ToolPaths,
        disk_checker: Arc<dyn DiskSpaceChecker>,
        logger: AppLogger,
        max_concurrent: usize,
        min_free_disk_bytes: u64,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            db,
            paths,
            processes,
            tool_paths,
            disk_checker,
            logger,
            max_concurrent: max_concurrent.max(1),
            min_free_disk_bytes,
            events_tx,
            queue_state: Arc::new(Mutex::new(QueueState::default())),
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Uygulama kapanışı başlatıldığında kuyruğu dondurur ve çalışan tüm işlere
    /// `Pause` sinyali gönderir. Böylece alt süreçler sonlandırılırken hiçbir iş
    /// hatalı (`Failed`) işaretlenmez, `work_dir` korunur ve Rota 1 → Rota 2 fallback
    /// ile yeni yetim süreç başlatılmaz.
    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let guard = self.queue_state.lock().unwrap_or_else(|e| e.into_inner());
        for handle in guard.running.values() {
            let _ = handle.control_tx.send(JobControlSignal::Pause);
        }
    }

    /// Kapanış modunu etkinleştirir ve çalışan işçi görevlerinin `Paused` durumunu
    /// güvenle kaydetmesini en fazla `timeout` kadar bekler.
    pub async fn shutdown_and_pause_all(&self, timeout: Duration) {
        self.begin_shutdown();
        let waiters: Vec<watch::Receiver<bool>> = {
            let guard = self.queue_state.lock().unwrap_or_else(|e| e.into_inner());
            guard.running.values().map(|h| h.done_rx.clone()).collect()
        };
        if waiters.is_empty() {
            return;
        }
        let _ = tokio::time::timeout(timeout, async move {
            for mut rx in waiters {
                let _ = rx.wait_for(|&done| done).await;
            }
        })
        .await;
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<OrchestratorEvent> {
        self.events_tx.subscribe()
    }

    pub fn active_count(&self) -> usize {
        self.queue_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .running
            .len()
    }

    pub async fn list_jobs(&self) -> Result<Vec<DownloadJob>, OrchestratorError> {
        Ok(self.db.list_jobs().await?)
    }

    pub async fn get_job(&self, job_id: &str) -> Result<Option<DownloadJob>, OrchestratorError> {
        Ok(self.db.get_job(job_id.to_owned()).await?)
    }

    pub async fn list_history(
        &self,
        limit: Option<usize>,
    ) -> Result<Vec<DownloadHistoryEntry>, OrchestratorError> {
        Ok(self.db.list_history(limit).await?)
    }

    /// Yeni bir indirmeyi doğrular, SQLite kuyruğuna (`Sırada`) ekler ve kuyruk pompasını tetikler.
    pub async fn enqueue(&self, request: EnqueueRequest) -> Result<DownloadJob, OrchestratorError> {
        self.enqueue_internal(request, None).await
    }

    /// `bridge_inbox` satırını tek SQLite transaction'ı içinde atomik olarak `downloads` kuyruğuna
    /// geçirip `bridge_inbox.status = 'processed'` işaretler (çökme anında çifte işi önler).
    pub async fn enqueue_from_inbox(
        &self,
        request: EnqueueRequest,
        inbox_id: String,
    ) -> Result<DownloadJob, OrchestratorError> {
        self.enqueue_internal(request, Some(inbox_id)).await
    }

    async fn enqueue_internal(
        &self,
        request: EnqueueRequest,
        inbox_id: Option<String>,
    ) -> Result<DownloadJob, OrchestratorError> {
        let _route = select_route(&request.url, request.inline_manifest.as_ref())
            .map_err(|code| OrchestratorError::UserMessage(user_friendly_message(code)))?;

        let job_id = Uuid::new_v4().to_string();
        let work_dir = self.paths.work_dir_for_job(&job_id)?;
        tokio::fs::create_dir_all(&work_dir).await?;

        let mut manifest_rel_path = None;
        let mut effective_base_url = request.base_url.clone();

        if let Some(inline) = &request.inline_manifest {
            let file_name = format!("input.{}", inline.kind.extension());
            let manifest_path = work_dir.join(&file_name);
            tokio::fs::write(&manifest_path, inline.content.as_bytes()).await?;
            manifest_rel_path = Some(file_name);
            if effective_base_url.is_none() {
                effective_base_url = inline.base_url.clone();
            }
        }

        let now = Utc::now();
        let job = DownloadJob {
            id: job_id.clone(),
            url: request.url.trim().to_owned(),
            page_url: request
                .page_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            title: request
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            thumbnail_url: None,
            duration_secs: None,
            format: request.format,
            quality: request.quality,
            status: DownloadStatus::Queued,
            progress_percent: 0.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed_bytes_per_sec: None,
            eta_secs: None,
            work_dir: work_dir.to_string_lossy().into_owned(),
            output_path: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        };

        let context = JobExecutionContext {
            base_url: effective_base_url,
            headers: request.headers,
            manifest_rel_path,
        };

        if let Some(inbox_id) = inbox_id {
            self.db
                .insert_job_with_context_for_inbox(job.clone(), context, inbox_id)
                .await?;
        } else {
            self.db
                .insert_job_with_context(job.clone(), context)
                .await?;
        }
        self.emit(OrchestratorEvent::JobUpdated(job.clone()));

        self.pump_queue().await;

        let fresh = self.db.get_job(job_id).await?.unwrap_or(job);
        Ok(fresh)
    }

    async fn signal_and_await_running_worker(&self, job_id: &str, sig: JobControlSignal) {
        loop {
            let done_waiter = {
                let guard = self.queue_state.lock().unwrap_or_else(|e| e.into_inner());
                guard.running.get(job_id).map(|handle| {
                    let _ = handle.control_tx.send(sig);
                    handle.done_rx.clone()
                })
            };
            let Some(mut rx) = done_waiter else {
                break;
            };
            let _ = rx.wait_for(|&done| done).await;
        }
    }

    /// İşi duraklatır: alt süreç grubunu temiz sonlandırır, `work_dir` klasörünü KORUR,
    /// durumu `Duraklatıldı` yapar ve sıradaki işi başlatır.
    pub async fn pause_job(&self, job_id: &str) -> Result<DownloadJob, OrchestratorError> {
        let existing = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;

        if matches!(
            existing.status,
            DownloadStatus::Completed | DownloadStatus::Failed
        ) {
            return Err(OrchestratorError::InvalidState(format!(
                "bu durumdaki iş duraklatılamaz (mevcut: {:?})",
                existing.status
            )));
        }

        // `Queued` işin `pump_queue` tarafından bu arada başlatılmasını engellemek için
        // önce atomik durum geçişi yap, ardından olası çalışan işçiyi tamamen durdur.
        let _ = self
            .db
            .transition_job_status_if(
                job_id.to_owned(),
                DownloadStatus::Queued,
                DownloadStatus::Paused,
                None,
            )
            .await?;

        self.signal_and_await_running_worker(job_id, JobControlSignal::Pause)
            .await;

        // İşçi durdurma sırasında zaten başarıyla `Completed` olduysa tamamlanmış kaydı bozma!
        let latest = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        if latest.status == DownloadStatus::Completed {
            return Err(OrchestratorError::InvalidState(
                "iş duraklatma sırasında tamamlandı".to_owned(),
            ));
        }

        self.db
            .update_job_status(job_id.to_owned(), DownloadStatus::Paused, None)
            .await?;

        let updated = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        self.emit(OrchestratorEvent::JobUpdated(updated.clone()));

        self.pump_queue().await;
        Ok(updated)
    }

    /// Duraklatılmış bir işi mevcut `work_dir` üzerinden kaldığı yerden sürdürür.
    pub async fn resume_job(&self, job_id: &str) -> Result<DownloadJob, OrchestratorError> {
        let existing = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;

        if !matches!(existing.status, DownloadStatus::Paused) {
            return Err(OrchestratorError::InvalidState(format!(
                "yalnızca duraklatılmış işler devam ettirilebilir (mevcut: {:?})",
                existing.status
            )));
        }

        let work_dir_missing = !tokio::fs::try_exists(Path::new(&existing.work_dir))
            .await
            .unwrap_or(false);
        self.db
            .prepare_job_for_retry(job_id.to_owned(), work_dir_missing)
            .await?;

        let queued = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        self.emit(OrchestratorEvent::JobUpdated(queued.clone()));

        self.pump_queue().await;

        let fresh = self.db.get_job(job_id.to_owned()).await?.unwrap_or(queued);
        Ok(fresh)
    }

    /// İşi iptal eder: alt süreç grubunu temiz sonlandırır, `work_dir` klasörünü diskten
    /// tamamen siler ve sıradaki işi başlatır.
    pub async fn cancel_job(&self, job_id: &str) -> Result<DownloadJob, OrchestratorError> {
        let existing = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;

        if existing.status == DownloadStatus::Completed {
            return Err(OrchestratorError::InvalidState(
                "tamamlanmış iş iptal edilemez".to_owned(),
            ));
        }

        let cancel_msg = user_friendly_message(UserErrorCode::Cancelled).to_owned();
        let _ = self
            .db
            .transition_job_status_if(
                job_id.to_owned(),
                DownloadStatus::Queued,
                DownloadStatus::Failed,
                Some(cancel_msg.clone()),
            )
            .await?;

        self.signal_and_await_running_worker(job_id, JobControlSignal::Cancel)
            .await;

        // İşçi iptal sinyali işlenirken zaten başarıyla `Completed` olduysa kaydı ezme!
        let latest = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        if latest.status == DownloadStatus::Completed {
            return Err(OrchestratorError::InvalidState(
                "iş iptal sırasında tamamlandı".to_owned(),
            ));
        }

        let work_dir = PathBuf::from(&existing.work_dir);
        remove_dir_if_exists(&work_dir).await;

        self.db
            .update_job_status(
                job_id.to_owned(),
                DownloadStatus::Failed,
                Some(cancel_msg.clone()),
            )
            .await?;

        let updated = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        self.emit(OrchestratorEvent::JobUpdated(updated.clone()));

        self.pump_queue().await;
        Ok(updated)
    }

    /// Başarısız veya iptal edilmiş bir işi yeniden dener.
    /// Eğer `work_dir` diskte mevcut değilse veya devam edilebilir `out`/`tmp` kalıntısı yoksa
    /// kayıtlı yüzde ve indirilen bayt değeri kesin olarak `0`'a sıfırlanır.
    pub async fn retry_job(&self, job_id: &str) -> Result<DownloadJob, OrchestratorError> {
        let existing = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;

        if existing.status.is_active() || existing.status == DownloadStatus::Completed {
            return Err(OrchestratorError::InvalidState(format!(
                "aktif veya tamamlanmış iş yeniden denenemez (mevcut: {:?})",
                existing.status
            )));
        }

        let work_dir_path = Path::new(&existing.work_dir);
        let has_resumable_artifacts = has_any_file_in_dir(&work_dir_path.join("out")).await
            || has_any_file_in_dir(&work_dir_path.join("tmp")).await;
        let reset_progress = !has_resumable_artifacts;

        self.db
            .prepare_job_for_retry(job_id.to_owned(), reset_progress)
            .await?;

        let queued = self
            .db
            .get_job(job_id.to_owned())
            .await?
            .ok_or_else(|| OrchestratorError::JobNotFound(job_id.to_owned()))?;
        self.emit(OrchestratorEvent::JobUpdated(queued.clone()));

        self.pump_queue().await;

        let fresh = self.db.get_job(job_id.to_owned()).await?.unwrap_or(queued);
        Ok(fresh)
    }

    /// İşi listeden kaldırır; çalışıyorsa önce temiz sonlandırır ve `work_dir` klasörünü siler.
    pub async fn remove_job(&self, job_id: &str) -> Result<bool, OrchestratorError> {
        let Some(existing) = self.db.get_job(job_id.to_owned()).await? else {
            return Ok(false);
        };

        let cancel_msg = user_friendly_message(UserErrorCode::Cancelled).to_owned();
        let _ = self
            .db
            .transition_job_status_if(
                job_id.to_owned(),
                DownloadStatus::Queued,
                DownloadStatus::Failed,
                Some(cancel_msg),
            )
            .await?;

        self.signal_and_await_running_worker(job_id, JobControlSignal::Cancel)
            .await;

        remove_dir_if_exists(Path::new(&existing.work_dir)).await;
        let deleted = self.db.delete_job(job_id.to_owned()).await?;
        self.pump_queue().await;
        Ok(deleted)
    }

    /// Boş slot oldukça `Sırada` durumundaki işleri en fazla `max_concurrent` (2) eşzamanlılıkla başlatır.
    pub async fn pump_queue(&self) {
        if self.is_shutting_down() {
            return;
        }

        let queued_jobs = match self.db.list_queued_jobs_fifo().await {
            Ok(jobs) => jobs,
            Err(err) => {
                self.logger
                    .error(None, format!("kuyruk listesi okunamadı: {err}"))
                    .await;
                return;
            }
        };

        for job in queued_jobs {
            if self.is_shutting_down() {
                break;
            }
            let maybe_channels = {
                let mut guard = self.queue_state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.running.len() >= self.max_concurrent {
                    break;
                }
                if guard.running.contains_key(&job.id) {
                    continue;
                }
                let (control_tx, control_rx) = watch::channel(JobControlSignal::Running);
                let (done_tx, done_rx) = watch::channel(false);
                guard.running.insert(
                    job.id.clone(),
                    RunningJobHandle {
                        control_tx,
                        done_rx,
                    },
                );
                Some((control_rx, done_tx))
            };

            if let Some((control_rx, done_tx)) = maybe_channels {
                let orchestrator = self.clone();
                let job_id = job.id.clone();
                tokio::spawn(async move {
                    orchestrator.run_worker(job_id, control_rx, done_tx).await;
                });
            }
        }
    }

    fn pump_queue_boxed(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(self.pump_queue())
    }

    async fn run_worker(
        &self,
        job_id: String,
        mut control_rx: watch::Receiver<JobControlSignal>,
        done_tx: watch::Sender<bool>,
    ) {
        {
            let _slot_guard = WorkerSlotGuard {
                queue_state: Arc::clone(&self.queue_state),
                job_id: job_id.clone(),
                done_tx,
            };
            self.execute_job_lifecycle(&job_id, &mut control_rx).await;
        }

        // Boşalan slotu doldurmak için sıradaki işi tetikle.
        self.pump_queue_boxed().await;
    }

    async fn execute_job_lifecycle(
        &self,
        job_id: &str,
        control_rx: &mut watch::Receiver<JobControlSignal>,
    ) {
        let Some(job) = (match self.db.get_job(job_id.to_owned()).await {
            Ok(j) => j,
            Err(err) => {
                self.logger
                    .error(Some(job_id), format!("iş kaydı okunamadı: {err}"))
                    .await;
                return;
            }
        }) else {
            return;
        };

        // İş slot rezervasyonu sırasında duraklatılmış veya iptal edilmiş olabilir.
        if job.status != DownloadStatus::Queued || *control_rx.borrow() != JobControlSignal::Running
        {
            return;
        }

        let context = match self.db.get_job_context(job_id.to_owned()).await {
            Ok(Some(ctx)) => ctx,
            Ok(None) => JobExecutionContext::default(),
            Err(err) => {
                self.logger
                    .error(Some(job_id), format!("iş bağlamı okunamadı: {err}"))
                    .await;
                JobExecutionContext::default()
            }
        };

        let settings = match self
            .db
            .load_settings(
                self.paths
                    .default_download_dir
                    .to_string_lossy()
                    .into_owned(),
            )
            .await
        {
            Ok(s) => s,
            Err(err) => {
                self.logger
                    .warn(
                        Some(job_id),
                        format!("ayarlar okunamadı, varsayılan kullanılıyor: {err}"),
                    )
                    .await;
                damla_shared::AppSettings::with_default_download_dir(
                    self.paths
                        .default_download_dir
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        };

        let download_dir = PathBuf::from(&settings.download_dir);

        // 1. Ön Kontrol: Hedef diskte en az 200 MB boş alan kontrolü.
        if let Err(err) = ensure_sufficient_disk_space(
            Arc::clone(&self.disk_checker),
            download_dir.clone(),
            self.min_free_disk_bytes,
        )
        .await
        {
            self.logger
                .error(
                    Some(job_id),
                    format!("disk boş alanı kontrolü reddedildi: {err}"),
                )
                .await;
            let code = match err {
                DiskSpaceError::Insufficient { .. } => UserErrorCode::InsufficientDiskSpace,
                DiskSpaceError::QueryFailed { .. } | DiskSpaceError::Join(_) => {
                    UserErrorCode::PermissionDenied
                }
            };
            self.fail_job(job_id, code).await;
            return;
        }

        // 2. Durumu `Hazırlanıyor` yap ve çalışma dizinini oluştur.
        let work_dir = PathBuf::from(&job.work_dir);
        if let Err(err) = tokio::fs::create_dir_all(&work_dir).await {
            self.logger
                .error(
                    Some(job_id),
                    format!("work_dir oluşturulamadı ({}): {err}", work_dir.display()),
                )
                .await;
            self.fail_job(job_id, UserErrorCode::PermissionDenied).await;
            return;
        }

        self.set_status_and_emit(job_id, DownloadStatus::Preparing, None)
            .await;

        // 3. Canlı progress + META| akışı için dinleyici görevi başlat.
        let (live_tx, live_rx) = mpsc::unbounded_channel::<RouteLiveEvent>();
        let live_db = self.db.clone();
        let live_events = self.events_tx.clone();
        let live_job_id = job_id.to_owned();
        let initial_tracker = MonotonicProgressTracker::seed_from_persisted(
            job.progress_percent,
            job.downloaded_bytes,
            job.total_bytes,
        );
        let live_task = tokio::spawn(run_live_event_consumer(
            live_job_id,
            live_db,
            live_events,
            initial_tracker,
            live_rx,
        ));

        // 4. Yönlendirme: Rota 1 (`N_m3u8DL-RE`) veya Rota 2 (`yt-dlp`).
        let route = if context.manifest_rel_path.is_some() {
            DownloadRoute::StreamManifest
        } else {
            match select_route(&job.url, None) {
                Ok(r) => r,
                Err(code) => {
                    drop(live_tx);
                    let _ = live_task.await;
                    self.fail_job(job_id, code).await;
                    return;
                }
            }
        };

        let raw_output = match route {
            DownloadRoute::StreamManifest => {
                let input_owned = if let Some(rel) = &context.manifest_rel_path {
                    let staged = work_dir.join(rel);
                    if tokio::fs::try_exists(&staged).await.unwrap_or(false) {
                        staged.to_string_lossy().into_owned()
                    } else {
                        job.url.clone()
                    }
                } else {
                    job.url.clone()
                };

                let r1_params = Route1Params {
                    job_id,
                    nm3u8dl_path: &self.tool_paths.nm3u8dl,
                    ffmpeg_path: &self.tool_paths.ffmpeg,
                    input: &input_owned,
                    base_url: context.base_url.as_deref(),
                    headers: &context.headers,
                    format: job.format,
                    quality: job.quality,
                    speed_limit: settings.speed_limit,
                    subtitle_mode: settings.subtitle_mode,
                    work_dir: &work_dir,
                };

                match execute_route1(
                    &self.processes,
                    &r1_params,
                    &self.logger,
                    &live_tx,
                    control_rx,
                )
                .await
                {
                    Route1Outcome::Downloaded { output_file, .. } => Ok(output_file),
                    Route1Outcome::Interrupted(sig) => Err(WorkerAbort::Interrupted(sig)),
                    Route1Outcome::Failed {
                        classification,
                        details,
                    } => {
                        if self.is_shutting_down()
                            || *control_rx.borrow() == JobControlSignal::Pause
                        {
                            Err(WorkerAbort::Interrupted(JobControlSignal::Pause))
                        } else if *control_rx.borrow() == JobControlSignal::Cancel {
                            Err(WorkerAbort::Interrupted(JobControlSignal::Cancel))
                        } else if classification.is_drm {
                            self.logger
                                .info(
                                    Some(job_id),
                                    "DRM korumalı içerik nedeniyle Rota 2 fallback atlandı",
                                )
                                .await;
                            Err(WorkerAbort::Failed(UserErrorCode::DrmProtected))
                        } else if let Some(fallback_url) =
                            resolve_route2_fallback_url(&job.url, job.page_url.as_deref())
                        {
                            self.logger
                                .warn(
                                    Some(job_id),
                                    format!(
                                        "Rota 1 başarısız ({details}); geçerli http(s) URL ile Rota 2 fallback deneniyor"
                                    ),
                                )
                                .await;
                            // Rota 1'den kalan kısmi/bozuk çıktılar `yt-dlp --no-overwrites` ile
                            // çakışmaması için fallback öncesinde `<work_dir>/out` temizlenir.
                            remove_dir_if_exists(&work_dir.join("out")).await;
                            let r2_params = Route2Params {
                                job_id,
                                yt_dlp_path: &self.tool_paths.yt_dlp,
                                deno_path: &self.tool_paths.deno,
                                bin_dir: &self.tool_paths.bin_dir,
                                url: &fallback_url,
                                headers: &context.headers,
                                format: job.format,
                                quality: job.quality,
                                speed_limit: settings.speed_limit,
                                subtitle_mode: settings.subtitle_mode,
                                work_dir: &work_dir,
                            };
                            match execute_route2(
                                &self.processes,
                                &r2_params,
                                &self.logger,
                                &live_tx,
                                control_rx,
                            )
                            .await
                            {
                                Route2Outcome::Downloaded { output_file, .. } => Ok(output_file),
                                Route2Outcome::Interrupted(sig) => {
                                    Err(WorkerAbort::Interrupted(sig))
                                }
                                Route2Outcome::Failed {
                                    classification: r2_class,
                                    ..
                                } => Err(WorkerAbort::Failed(r2_class.code)),
                            }
                        } else {
                            self.logger
                                .info(
                                    Some(job_id),
                                    "Geçerli http(s) URL yok (saf yerel blob); yt-dlp fallback yapılmadı",
                                )
                                .await;
                            Err(WorkerAbort::Failed(classification.code))
                        }
                    }
                }
            }
            DownloadRoute::WebMedia => {
                let r2_params = Route2Params {
                    job_id,
                    yt_dlp_path: &self.tool_paths.yt_dlp,
                    deno_path: &self.tool_paths.deno,
                    bin_dir: &self.tool_paths.bin_dir,
                    url: &job.url,
                    headers: &context.headers,
                    format: job.format,
                    quality: job.quality,
                    speed_limit: settings.speed_limit,
                    subtitle_mode: settings.subtitle_mode,
                    work_dir: &work_dir,
                };
                match execute_route2(
                    &self.processes,
                    &r2_params,
                    &self.logger,
                    &live_tx,
                    control_rx,
                )
                .await
                {
                    Route2Outcome::Downloaded { output_file, .. } => Ok(output_file),
                    Route2Outcome::Interrupted(sig) => Err(WorkerAbort::Interrupted(sig)),
                    Route2Outcome::Failed { classification, .. } => {
                        Err(WorkerAbort::Failed(classification.code))
                    }
                }
            }
        };

        // Canlı progress / META| dinleyicisinin tüm bekleyen mesajları DB'ye yazmasını bekle.
        drop(live_tx);
        let _ = live_task.await;

        let raw_output_path = match raw_output {
            Ok(p) => p,
            Err(WorkerAbort::Interrupted(sig)) => {
                self.handle_interruption(job_id, &work_dir, sig).await;
                return;
            }
            Err(WorkerAbort::Failed(_)) if self.is_shutting_down() => {
                self.handle_interruption(job_id, &work_dir, JobControlSignal::Pause)
                    .await;
                return;
            }
            Err(WorkerAbort::Failed(code)) => {
                self.fail_job(job_id, code).await;
                return;
            }
        };

        // 5. Ortak Çıkış Garantisi: Birleştirme / Kurtarma / Zorunlu `ffprobe` Doğrulaması.
        if self.is_shutting_down() {
            self.handle_interruption(job_id, &work_dir, JobControlSignal::Pause)
                .await;
            return;
        }
        let sig_before_merge = *control_rx.borrow();
        if sig_before_merge != JobControlSignal::Running {
            self.handle_interruption(job_id, &work_dir, sig_before_merge)
                .await;
            return;
        }

        self.set_status_and_emit(job_id, DownloadStatus::Merging, None)
            .await;

        let verified = match job.format {
            MediaFormat::VideoMp4 => {
                ensure_valid_mp4(
                    &self.processes,
                    &self.tool_paths.ffmpeg,
                    &self.tool_paths.ffprobe,
                    &raw_output_path,
                    &work_dir,
                    &self.logger,
                    job_id,
                    control_rx,
                )
                .await
            }
            MediaFormat::AudioMp3 => {
                ensure_valid_mp3(
                    &self.processes,
                    &self.tool_paths.ffmpeg,
                    &self.tool_paths.ffprobe,
                    &raw_output_path,
                    &work_dir,
                    &self.logger,
                    job_id,
                    control_rx,
                )
                .await
            }
        };

        let (verified_path, probe) = match verified {
            Ok(res) => res,
            Err(MediaError::Interrupted(sig)) => {
                self.handle_interruption(job_id, &work_dir, sig).await;
                return;
            }
            Err(_) if self.is_shutting_down() => {
                self.handle_interruption(job_id, &work_dir, JobControlSignal::Pause)
                    .await;
                return;
            }
            Err(err) => {
                self.logger
                    .error(
                        Some(job_id),
                        format!("çıktı doğrulama/dönüştürme başarısız: {err}"),
                    )
                    .await;
                // Bozuk ara çıktıları temizle ki `Tekrar Dene` (`--no-overwrites` / `find_primary_output_file`)
                // aynı bozuk dosyaya takılı kalmasın (varsa `input.<ext>` yerel manifesti korunur).
                remove_dir_if_exists(&work_dir.join("out")).await;
                remove_dir_if_exists(&work_dir.join("tmp")).await;
                remove_dir_if_exists(&work_dir.join("post")).await;
                let _ = tokio::fs::remove_file(
                    work_dir.join(crate::engine::route2_ytdlp::FINAL_PATH_FILENAME),
                )
                .await;
                self.fail_job(job_id, UserErrorCode::OutputVerificationFailed)
                    .await;
                return;
            }
        };

        // 6. Atomik Benzersiz Dosya Adı Rezervasyonu (`create_new(true)`) + Güvenli Taşıma.
        if self.is_shutting_down() {
            self.handle_interruption(job_id, &work_dir, JobControlSignal::Pause)
                .await;
            return;
        }
        let sig_before_deliver = *control_rx.borrow();
        if sig_before_deliver != JobControlSignal::Running {
            self.handle_interruption(job_id, &work_dir, sig_before_deliver)
                .await;
            return;
        }

        let latest_job = self
            .db
            .get_job(job_id.to_owned())
            .await
            .ok()
            .flatten()
            .unwrap_or(job);

        let fallback_stem = match latest_job.format {
            MediaFormat::VideoMp4 => "Damla Video",
            MediaFormat::AudioMp3 => "Damla Ses",
        };
        let desired_stem = latest_job
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| fallback_stem.to_owned());
        let ext = latest_job.format.file_extension().to_owned();
        let src_for_move = verified_path.clone();
        let dl_dir_for_move = download_dir.clone();

        let delivered = tokio::task::spawn_blocking(move || {
            let reserved =
                reserve_unique_output_path(&dl_dir_for_move, &desired_stem, &ext, fallback_stem)?;
            reserved.commit_from(&src_for_move)
        })
        .await;

        let final_path = match delivered {
            Ok(Ok(path)) => path,
            Ok(Err(err)) => {
                self.logger
                    .error(
                        Some(job_id),
                        format!("çıktı hedef klasöre taşınamadı: {err}"),
                    )
                    .await;
                self.fail_job(job_id, UserErrorCode::PermissionDenied).await;
                return;
            }
            Err(join_err) => {
                self.logger
                    .error(
                        Some(job_id),
                        format!("dosya taşıma görevi başarısız oldu: {join_err}"),
                    )
                    .await;
                self.fail_job(job_id, UserErrorCode::Unknown).await;
                return;
            }
        };

        // 7. İş kaydını `Tamamlandı` yap + `download_history` tablosuna kaydet + `work_dir` temizle.
        let history_id = Uuid::new_v4().to_string();
        match self
            .db
            .mark_job_completed(
                job_id.to_owned(),
                final_path.to_string_lossy().into_owned(),
                probe.size_bytes,
                history_id,
            )
            .await
        {
            Ok(Some(completed_job)) => {
                remove_dir_if_exists(&work_dir).await;
                self.emit(OrchestratorEvent::JobCompleted(completed_job.clone()));
                self.emit(OrchestratorEvent::JobUpdated(completed_job));
            }
            Ok(None) => {
                remove_dir_if_exists(&work_dir).await;
            }
            Err(err) => {
                self.logger
                    .error(
                        Some(job_id),
                        format!("tamamlama kaydı veritabanına yazılamadı: {err}"),
                    )
                    .await;
            }
        }
    }

    async fn handle_interruption(&self, job_id: &str, work_dir: &Path, sig: JobControlSignal) {
        match sig {
            JobControlSignal::Pause => {
                // `work_dir` korunur!
                self.set_status_and_emit(job_id, DownloadStatus::Paused, None)
                    .await;
            }
            JobControlSignal::Cancel => {
                remove_dir_if_exists(work_dir).await;
                let msg = user_friendly_message(UserErrorCode::Cancelled).to_owned();
                self.set_status_and_emit(job_id, DownloadStatus::Failed, Some(msg))
                    .await;
            }
            JobControlSignal::Running => {}
        }
    }

    async fn set_status_and_emit(
        &self,
        job_id: &str,
        status: DownloadStatus,
        error_message: Option<String>,
    ) {
        let _ = self
            .db
            .update_job_status(job_id.to_owned(), status, error_message)
            .await;
        if let Ok(Some(job)) = self.db.get_job(job_id.to_owned()).await {
            self.emit(OrchestratorEvent::JobUpdated(job));
        }
    }

    async fn fail_job(&self, job_id: &str, code: UserErrorCode) {
        let msg = user_friendly_message(code).to_owned();
        let _ = self
            .db
            .update_job_status(job_id.to_owned(), DownloadStatus::Failed, Some(msg.clone()))
            .await;
        self.emit(OrchestratorEvent::JobFailed {
            job_id: job_id.to_owned(),
            message: msg,
        });
        if let Ok(Some(job)) = self.db.get_job(job_id.to_owned()).await {
            self.emit(OrchestratorEvent::JobUpdated(job));
        }
    }

    fn emit(&self, event: OrchestratorEvent) {
        let _ = self.events_tx.send(event);
    }
}

enum WorkerAbort {
    Interrupted(JobControlSignal),
    Failed(UserErrorCode),
}

async fn run_live_event_consumer(
    job_id: String,
    db: Database,
    events_tx: broadcast::Sender<OrchestratorEvent>,
    mut tracker: MonotonicProgressTracker,
    mut rx: mpsc::UnboundedReceiver<RouteLiveEvent>,
) {
    let mut current_status = DownloadStatus::Preparing;
    let mut last_db_flush = Instant::now() - PROGRESS_DB_THROTTLE;
    let mut last_saved_percent = tracker.snapshot().percent;
    let mut last_saved_bytes = tracker.snapshot().downloaded_bytes;
    let mut had_progress_update = false;

    while let Some(ev) = rx.recv().await {
        match ev {
            RouteLiveEvent::Meta(meta) => {
                let _ = db
                    .update_job_metadata(
                        job_id.clone(),
                        meta.title,
                        meta.thumbnail_url,
                        meta.duration_secs,
                    )
                    .await;
                if let Ok(Some(job)) = db.get_job(job_id.clone()).await {
                    let _ = events_tx.send(OrchestratorEvent::JobUpdated(job));
                }
            }
            RouteLiveEvent::Progress(parsed) => {
                had_progress_update = true;
                let snap = tracker.apply(parsed);
                if current_status != DownloadStatus::Merging {
                    current_status = DownloadStatus::Downloading;
                }

                let update = ProgressUpdate {
                    job_id: job_id.clone(),
                    status: current_status,
                    progress_percent: snap.percent,
                    downloaded_bytes: snap.downloaded_bytes,
                    total_bytes: snap.total_bytes,
                    speed_bytes_per_sec: snap.speed_bytes_per_sec,
                    eta_secs: snap.eta_secs,
                };
                let _ = events_tx.send(OrchestratorEvent::Progress(update.clone()));

                let now = Instant::now();
                let percent_delta = (snap.percent - last_saved_percent).abs();
                if now.duration_since(last_db_flush) >= PROGRESS_DB_THROTTLE
                    || percent_delta >= 1.0
                    || parsed.is_finished
                {
                    let _ = db.update_job_progress(update).await;
                    last_db_flush = now;
                    last_saved_percent = snap.percent;
                    last_saved_bytes = snap.downloaded_bytes;
                }
            }
            RouteLiveEvent::Merging => {
                if current_status != DownloadStatus::Merging {
                    current_status = DownloadStatus::Merging;
                    let _ = db
                        .update_job_status(job_id.clone(), DownloadStatus::Merging, None)
                        .await;
                    if let Ok(Some(job)) = db.get_job(job_id.clone()).await {
                        let _ = events_tx.send(OrchestratorEvent::JobUpdated(job));
                    }
                }
            }
        }
    }

    // Son ilerleme anlık görüntüsünü mutlaka diske yaz.
    let snap = tracker.snapshot();
    if had_progress_update
        && (snap.percent > last_saved_percent || snap.downloaded_bytes > last_saved_bytes)
    {
        let _ = db
            .update_job_progress(ProgressUpdate {
                job_id,
                status: current_status,
                progress_percent: snap.percent,
                downloaded_bytes: snap.downloaded_bytes,
                total_bytes: snap.total_bytes,
                speed_bytes_per_sec: snap.speed_bytes_per_sec,
                eta_secs: snap.eta_secs,
            })
            .await;
    }
}

async fn remove_dir_if_exists(dir: &Path) {
    if tokio::fs::try_exists(dir).await.unwrap_or(false) {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
}

async fn has_any_file_in_dir(dir: &Path) -> bool {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return false;
    };
    matches!(rd.next_entry().await, Ok(Some(_)))
}
