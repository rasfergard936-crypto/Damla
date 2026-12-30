#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};

use chrono::Utc;
use damla_shared::{Database, UserErrorCode, user_friendly_message};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::logging::AppLogger;
use crate::tools::{ToolBootstrapProgress, ToolError, ToolManager, ToolStepStage};

const TOTAL_MANAGED_TOOLS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootstrapPhase {
    Checking,
    Preparing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BootstrapStatusEvent {
    pub phase: BootstrapPhase,
    pub progress_percent: f64,
    pub message: String,
    pub missing_count: usize,
    pub completed_count: usize,
    pub total_count: usize,
}

impl BootstrapStatusEvent {
    pub fn checking() -> Self {
        Self {
            phase: BootstrapPhase::Checking,
            progress_percent: 0.0,
            message: "Damla ilk kullanım için hazırlanıyor...".to_owned(),
            missing_count: 0,
            completed_count: 0,
            total_count: TOTAL_MANAGED_TOOLS,
        }
    }

    pub fn ready() -> Self {
        Self {
            phase: BootstrapPhase::Ready,
            progress_percent: 100.0,
            message: "Hazır".to_owned(),
            missing_count: 0,
            completed_count: TOTAL_MANAGED_TOOLS,
            total_count: TOTAL_MANAGED_TOOLS,
        }
    }

    pub fn failed(message: String, missing_count: usize, completed_count: usize) -> Self {
        Self {
            phase: BootstrapPhase::Failed,
            progress_percent: 0.0,
            message,
            missing_count,
            completed_count,
            total_count: TOTAL_MANAGED_TOOLS,
        }
    }
}

type InFlightSlot = Option<watch::Receiver<Option<BootstrapStatusEvent>>>;

/// İlk açılış bileşen hazırlama akışını gerçek tek-uçuş (single-flight) paylaşımıyla yönetir.
/// Arayüzün yeniden bağlanması veya StrictMode çift çağrıları aynı anda çifte indirme başlatmaz
/// ve hata durumunda dahi eşzamanlı bekleyen tüm çağrılar aynı sonucu paylaşır.
#[derive(Clone)]
pub struct BootstrapManager {
    state: Arc<Mutex<BootstrapStatusEvent>>,
    in_flight: Arc<Mutex<InFlightSlot>>,
    daily_update_started: Arc<Mutex<bool>>,
}

struct InFlightGuard {
    in_flight: Arc<Mutex<InFlightSlot>>,
    result_tx: watch::Sender<Option<BootstrapStatusEvent>>,
    completed: bool,
}

impl InFlightGuard {
    fn finish(mut self, status: BootstrapStatusEvent) {
        self.completed = true;
        {
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            *guard = None;
        }
        let _ = self.result_tx.send(Some(status));
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.completed {
            {
                let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
            }
            let _ = self.result_tx.send(Some(BootstrapStatusEvent::failed(
                user_friendly_message(UserErrorCode::ToolSetupFailed).to_owned(),
                0,
                0,
            )));
        }
    }
}

impl BootstrapManager {
    pub fn new(initial_ready: bool) -> Self {
        let initial = if initial_ready {
            BootstrapStatusEvent::ready()
        } else {
            BootstrapStatusEvent::checking()
        };
        Self {
            state: Arc::new(Mutex::new(initial)),
            in_flight: Arc::new(Mutex::new(None)),
            daily_update_started: Arc::new(Mutex::new(false)),
        }
    }

    pub fn snapshot(&self) -> BootstrapStatusEvent {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn set_and_emit<F>(&self, status: BootstrapStatusEvent, emit: &F)
    where
        F: Fn(BootstrapStatusEvent),
    {
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard = status.clone();
        }
        emit(status);
    }

    /// 4 aracın diskte mevcut olduğunu doğrular; eksikler varsa sakin tek satırlık ilerleme
    /// bildirimleriyle indirip SHA-256 doğrulamasından geçirir.
    pub async fn ensure_ready<F>(
        &self,
        tools: &ToolManager,
        db: &Database,
        logger: &AppLogger,
        emit: F,
    ) -> BootstrapStatusEvent
    where
        F: Fn(BootstrapStatusEvent) + Send + Sync + 'static,
    {
        let existing_rx_or_guard = {
            let mut slot = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing_rx) = slot.as_ref() {
                Err(existing_rx.clone())
            } else {
                let (tx, rx) = watch::channel(None);
                *slot = Some(rx);
                Ok(InFlightGuard {
                    in_flight: Arc::clone(&self.in_flight),
                    result_tx: tx,
                    completed: false,
                })
            }
        };

        let flight_guard = match existing_rx_or_guard {
            Ok(guard) => guard,
            Err(mut rx) => {
                let _ = rx.wait_for(|res| res.is_some()).await;
                return rx.borrow().clone().unwrap_or_else(|| self.snapshot());
            }
        };

        let missing = tools.missing_tools().await;
        if missing.is_empty() {
            let ready = BootstrapStatusEvent::ready();
            self.set_and_emit(ready.clone(), &emit);
            self.spawn_daily_update_once(tools.clone(), db.clone(), logger.clone());
            flight_guard.finish(ready.clone());
            return ready;
        }

        let missing_count = missing.len();
        let initial_preparing = BootstrapStatusEvent {
            phase: BootstrapPhase::Preparing,
            progress_percent: 0.0,
            message: "Damla ilk kullanım için hazırlanıyor...".to_owned(),
            missing_count,
            completed_count: 0,
            total_count: missing_count,
        };
        self.set_and_emit(initial_preparing, &emit);

        let state_ref = Arc::clone(&self.state);
        let emit_arc = Arc::new(emit);
        let emit_cb = Arc::clone(&emit_arc);

        let result = tools
            .ensure_all_tools_with_progress(Some(db), move |progress: ToolBootstrapProgress| {
                let message = progress_message(&progress);
                let event = BootstrapStatusEvent {
                    phase: BootstrapPhase::Preparing,
                    progress_percent: progress.overall_percent.clamp(0.0, 100.0),
                    message,
                    missing_count: progress.total_missing,
                    completed_count: progress.completed_count,
                    total_count: progress.total_missing,
                };
                {
                    let mut guard = state_ref.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = event.clone();
                }
                emit_cb(event);
            })
            .await;

        let final_status = match result {
            Ok(()) => {
                let ready = BootstrapStatusEvent::ready();
                self.set_and_emit(ready.clone(), emit_arc.as_ref());
                self.spawn_daily_update_once(tools.clone(), db.clone(), logger.clone());
                ready
            }
            Err(err) => {
                logger
                    .error(
                        None,
                        format!("ilk kurulum bileşen hazırlığı başarısız: {err}"),
                    )
                    .await;
                let code = classify_tool_error(&err);
                let failed = BootstrapStatusEvent::failed(
                    user_friendly_message(code).to_owned(),
                    missing_count,
                    0,
                );
                self.set_and_emit(failed.clone(), emit_arc.as_ref());
                failed
            }
        };

        flight_guard.finish(final_status.clone());
        final_status
    }

    pub(crate) fn spawn_daily_update_once(
        &self,
        tools: ToolManager,
        db: Database,
        logger: AppLogger,
    ) {
        let should_spawn = {
            let mut started = self
                .daily_update_started
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *started {
                false
            } else {
                *started = true;
                true
            }
        };

        if !should_spawn {
            return;
        }

        let task = async move {
            if let Err(err) = tools.update_yt_dlp_if_due(&db, Utc::now(), false).await {
                logger
                    .warn(
                        None,
                        format!("arka plan günlük araç kontrolü başarısız: {err}"),
                    )
                    .await;
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(task);
        } else {
            tauri::async_runtime::spawn(task);
        }
    }
}

pub fn classify_tool_error(err: &ToolError) -> UserErrorCode {
    match err {
        ToolError::ChecksumMismatch { .. }
        | ToolError::InvalidChecksumFormat(_)
        | ToolError::ChecksumEntryNotFound { .. }
        | ToolError::UnsafeArchivePath(_)
        | ToolError::SmokeTestFailed { .. } => UserErrorCode::ToolVerificationFailed,
        ToolError::Http(_) | ToolError::HttpStatus { .. } => UserErrorCode::ToolSetupFailed,
        _ => UserErrorCode::ToolSetupFailed,
    }
}

fn progress_message(progress: &ToolBootstrapProgress) -> String {
    match progress.stage {
        ToolStepStage::Downloading => "Damla ilk kullanım için hazırlanıyor...".to_owned(),
        ToolStepStage::Verifying => "İndirilen bileşenler doğrulanıyor...".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN_JARGON: &[&str] = &[
        "HLS",
        "DASH",
        "MKV",
        "M3U8",
        "MPD",
        "FFmpeg",
        "yt-dlp",
        "Deno",
        "N_m3u8DL-RE",
        "Muxing",
        "Sidecar",
        "HTTP 206",
        "stderr",
        "exit code",
        "RPS",
    ];

    #[test]
    fn bootstrap_messages_contain_no_forbidden_jargon() {
        let samples = [
            BootstrapStatusEvent::checking().message,
            BootstrapStatusEvent::ready().message,
            progress_message(&ToolBootstrapProgress {
                completed_count: 0,
                total_missing: 4,
                overall_percent: 25.0,
                stage: ToolStepStage::Downloading,
            }),
            progress_message(&ToolBootstrapProgress {
                completed_count: 1,
                total_missing: 4,
                overall_percent: 50.0,
                stage: ToolStepStage::Verifying,
            }),
        ];

        for msg in samples {
            let lower = msg.to_lowercase();
            for term in FORBIDDEN_JARGON {
                assert!(
                    !lower.contains(&term.to_lowercase()),
                    "Bootstrap mesajı yasaklı terim içeriyor: {term} -> {msg}"
                );
            }
        }
    }

    #[tokio::test]
    async fn ensure_ready_coalesces_concurrent_callers_even_on_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

        use crate::paths::AppPaths;
        use crate::platform_process::ProcessRegistry;
        use crate::tools::{TargetPlatform, ToolEndpoints};

        struct CountingDelayedFail(Arc<AtomicUsize>);
        impl Respond for CountingDelayedFail {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                self.0.fetch_add(1, Ordering::SeqCst);
                ResponseTemplate::new(503).set_delay(Duration::from_millis(120))
            }
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let hits = Arc::new(AtomicUsize::new(0));
        Mock::given(method("GET"))
            .and(path("/yt-dlp/SHA2-256SUMS"))
            .respond_with(CountingDelayedFail(Arc::clone(&hits)))
            .mount(&server)
            .await;

        let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
        paths.ensure_dirs().expect("dirs");
        let endpoints = ToolEndpoints {
            yt_dlp_base_url: format!("{}/yt-dlp", server.uri()),
            deno_base_url: format!("{}/deno", server.uri()),
            nm3u8dl_latest_api_url: format!("{}/nm3u8dl/releases/latest", server.uri()),
            ffmpeg_base_url: format!("{}/ffmpeg", server.uri()),
        };
        let tools = ToolManager::with_config(
            paths.clone(),
            TargetPlatform::LinuxX64,
            endpoints,
            ProcessRegistry::new(),
        )
        .expect("tools");
        let db = Database::open(paths.db_path.clone()).await.expect("db");
        let logger = AppLogger::new(paths.log_path.clone());
        let manager = BootstrapManager::new(false);

        let (r1, r2) = tokio::join!(
            manager.ensure_ready(&tools, &db, &logger, |_| {}),
            manager.ensure_ready(&tools, &db, &logger, |_| {}),
        );

        assert_eq!(r1.phase, BootstrapPhase::Failed);
        assert_eq!(r2.phase, BootstrapPhase::Failed);
        assert_eq!(r1.message, r2.message);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "Eşzamanlı StrictMode/yeniden bağlantı çağrıları tek uçuşta birleştirilmeli"
        );
        assert!(!manager.is_in_flight());

        // Sonraki açık tekrar deneme yeni bir ağ isteği başlatmalı.
        let r3 = manager.ensure_ready(&tools, &db, &logger, |_| {}).await;
        assert_eq!(r3.phase, BootstrapPhase::Failed);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn spawn_daily_update_once_works_outside_tokio_reactor() {
        use crate::paths::AppPaths;
        use crate::platform_process::ProcessRegistry;
        use crate::tools::{TargetPlatform, ToolEndpoints};

        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
        paths.ensure_dirs().expect("dirs");
        let endpoints = ToolEndpoints {
            yt_dlp_base_url: "http://127.0.0.1:1/yt-dlp".to_owned(),
            deno_base_url: "http://127.0.0.1:1/deno".to_owned(),
            nm3u8dl_latest_api_url: "http://127.0.0.1:1/nm3u8dl".to_owned(),
            ffmpeg_base_url: "http://127.0.0.1:1/ffmpeg".to_owned(),
        };
        let tools = ToolManager::with_config(
            paths.clone(),
            TargetPlatform::LinuxX64,
            endpoints,
            ProcessRegistry::new(),
        )
        .expect("tools");
        let db = tauri::async_runtime::block_on(Database::open(paths.db_path.clone())).expect("db");
        let logger = AppLogger::new(paths.log_path.clone());
        let manager = BootstrapManager::new(true);

        // Senkron Tauri `setup()` iş parçacığından (Tokio bağlamı dışından) paniklemeden çalışmalı.
        assert!(tokio::runtime::Handle::try_current().is_err());
        manager.spawn_daily_update_once(tools, db, logger);
    }
}
