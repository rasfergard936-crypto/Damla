#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use thiserror::Error;
use uuid::Uuid;

use crate::bridge::{BridgeDownloadPayload, BridgeInboxItem, BridgeInboxStatus};
use crate::models::{
    AppSettings, DownloadHistoryEntry, DownloadJob, DownloadStatus, InlineManifest,
    JobExecutionContext, MediaFormat, ProgressUpdate, SpeedLimit, SubtitleMode, ThemeMode, ToolId,
    ToolMetadata, VideoQuality,
};

const CURRENT_SCHEMA_VERSION: i32 = 3;
const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("veritabanı işlemi hatası: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("arka plan veritabanı görevi başarısız oldu: {0}")]
    Join(#[from] tokio::task::JoinError),
    #[error("veritabanı kilidi bozuldu")]
    LockPoisoned,
    #[error("veritabanında geçersiz değer ({column}): {value}")]
    InvalidRowValue { column: &'static str, value: String },
    #[error("veritabanı dizini oluşturulamadı: {0}")]
    Io(#[from] std::io::Error),
    #[error("serileştirme hatası: {0}")]
    Json(#[from] serde_json::Error),
}

/// Tüm SQLite okumalarını ve yazmalarını yalnızca `tokio::task::spawn_blocking`
/// içinde yürüten bloklamayan veritabanı katmanı.
///
/// Tablolar:
/// - `downloads` (iş listesi)
/// - `download_history` (tamamlanan indirme geçmişi)
/// - `settings` (kullanıcı ayarları)
/// - `tool_metadata` (yönetilen araç özetleri)
/// - `bridge_inbox` (tarayıcı köprüsünden gelen bekleyen istekler)
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl Database {
    /// Veritabanını açar, WAL/`foreign_keys`/`busy_timeout(5000)` ayarlar ve şema migration'larını uygular.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path_buf = path.as_ref().to_path_buf();
        let path_for_task = path_buf.clone();

        let conn = tokio::task::spawn_blocking(move || -> Result<Connection, DbError> {
            if let Some(parent) = path_for_task.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }

            let mut conn = Connection::open(&path_for_task)?;
            configure_connection(&conn)?;
            run_migrations(&mut conn)?;
            Ok(conn)
        })
        .await??;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path_buf,
        })
    }

    /// Veritabanını açar ve önceki oturumdan aktif durumda kalmış işleri
    /// `work_dir` klasörlerine dokunmadan `Duraklatıldı` durumuna geçirir.
    /// Ayrıca yarım kalmış `bridge_inbox` (`processing`) kayıtlarını tekrar `pending` yapar.
    pub async fn open_and_recover(path: impl AsRef<Path>) -> Result<(Self, usize), DbError> {
        let db = Self::open(path).await?;
        let recovered = db.recover_incomplete_jobs().await?;
        let _ = db.recover_stale_bridge_inbox_items().await?;
        Ok((db, recovered))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    async fn run_blocking<T, F>(&self, op: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DbError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| DbError::LockPoisoned)?;
            op(&mut guard)
        })
        .await?
    }

    /// Aktif (`preparing`, `downloading`, `merging`) kayıtları `paused` durumuna geçirir.
    /// `work_dir` alanı ve diskteki çalışma klasörleri korunur.
    pub async fn recover_incomplete_jobs(&self) -> Result<usize, DbError> {
        let now = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE downloads
                 SET status = ?1,
                     speed_bytes_per_sec = NULL,
                     eta_secs = NULL,
                     updated_at = ?2
                 WHERE status IN (?3, ?4, ?5)",
                params![
                    DownloadStatus::Paused.as_db_str(),
                    now,
                    DownloadStatus::Preparing.as_db_str(),
                    DownloadStatus::Downloading.as_db_str(),
                    DownloadStatus::Merging.as_db_str(),
                ],
            )?;
            Ok(changed)
        })
        .await
    }

    pub async fn insert_job(&self, job: DownloadJob) -> Result<(), DbError> {
        self.insert_job_with_context(job, JobExecutionContext::default())
            .await
    }

    pub async fn insert_job_with_context(
        &self,
        job: DownloadJob,
        context: JobExecutionContext,
    ) -> Result<(), DbError> {
        self.run_blocking(move |conn| {
            let headers_json = if context.headers.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&context.headers)?)
            };

            conn.execute(
                "INSERT INTO downloads (
                    id, url, page_url, title, thumbnail_url, duration_secs,
                    format, quality, status, progress_percent, downloaded_bytes,
                    total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                    output_path, error_message, created_at, updated_at,
                    base_url, headers_json, manifest_rel_path
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22
                )",
                params![
                    job.id,
                    job.url,
                    job.page_url,
                    job.title,
                    job.thumbnail_url,
                    job.duration_secs.map(u64_to_sqlite_i64),
                    job.format.as_db_str(),
                    job.quality.as_db_str(),
                    job.status.as_db_str(),
                    job.progress_percent,
                    u64_to_sqlite_i64(job.downloaded_bytes),
                    job.total_bytes.map(u64_to_sqlite_i64),
                    job.speed_bytes_per_sec.map(u64_to_sqlite_i64),
                    job.eta_secs.map(u64_to_sqlite_i64),
                    job.work_dir,
                    job.output_path,
                    job.error_message,
                    job.created_at.to_rfc3339(),
                    job.updated_at.to_rfc3339(),
                    context.base_url,
                    headers_json,
                    context.manifest_rel_path,
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Yeni indirme kaydını ekler ve isteğe bağlı olarak ilgili `bridge_inbox` satırını
    /// aynı `IMMEDIATE` SQLite transaction'ı içinde atomik olarak `processed` işaretler.
    pub async fn insert_job_with_context_for_inbox(
        &self,
        job: DownloadJob,
        context: JobExecutionContext,
        inbox_id: String,
    ) -> Result<(), DbError> {
        let now_str = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let headers_json = if context.headers.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&context.headers)?)
            };

            tx.execute(
                "INSERT INTO downloads (
                    id, url, page_url, title, thumbnail_url, duration_secs,
                    format, quality, status, progress_percent, downloaded_bytes,
                    total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                    output_path, error_message, created_at, updated_at,
                    base_url, headers_json, manifest_rel_path
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22
                )",
                params![
                    job.id,
                    job.url,
                    job.page_url,
                    job.title,
                    job.thumbnail_url,
                    job.duration_secs.map(u64_to_sqlite_i64),
                    job.format.as_db_str(),
                    job.quality.as_db_str(),
                    job.status.as_db_str(),
                    job.progress_percent,
                    u64_to_sqlite_i64(job.downloaded_bytes),
                    job.total_bytes.map(u64_to_sqlite_i64),
                    job.speed_bytes_per_sec.map(u64_to_sqlite_i64),
                    job.eta_secs.map(u64_to_sqlite_i64),
                    job.work_dir,
                    job.output_path,
                    job.error_message,
                    job.created_at.to_rfc3339(),
                    job.updated_at.to_rfc3339(),
                    context.base_url,
                    headers_json,
                    context.manifest_rel_path,
                ],
            )?;

            tx.execute(
                "UPDATE bridge_inbox
                 SET status = ?1,
                     job_id = ?2,
                     error_message = NULL,
                     processed_at = ?3
                 WHERE id = ?4",
                params![
                    BridgeInboxStatus::Processed.as_db_str(),
                    job.id,
                    now_str,
                    inbox_id,
                ],
            )?;

            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn get_job(&self, id: String) -> Result<Option<DownloadJob>, DbError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT
                    id, url, page_url, title, thumbnail_url, duration_secs,
                    format, quality, status, progress_percent, downloaded_bytes,
                    total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                    output_path, error_message, created_at, updated_at
                 FROM downloads
                 WHERE id = ?1",
            )?;
            let row = stmt.query_row(params![id], row_to_job_raw).optional()?;
            row.map(parse_job_raw).transpose()
        })
        .await
    }

    pub async fn get_job_context(
        &self,
        id: String,
    ) -> Result<Option<JobExecutionContext>, DbError> {
        self.run_blocking(move |conn| {
            let row = conn
                .query_row(
                    "SELECT base_url, headers_json, manifest_rel_path
                     FROM downloads
                     WHERE id = ?1",
                    params![id],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?;

            let Some((base_url, headers_json, manifest_rel_path)) = row else {
                return Ok(None);
            };

            let headers = match headers_json {
                Some(raw) if !raw.trim().is_empty() => {
                    serde_json::from_str::<Vec<(String, String)>>(&raw)?
                }
                _ => Vec::new(),
            };

            Ok(Some(JobExecutionContext {
                base_url,
                headers,
                manifest_rel_path,
            }))
        })
        .await
    }

    pub async fn list_jobs(&self) -> Result<Vec<DownloadJob>, DbError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT
                    id, url, page_url, title, thumbnail_url, duration_secs,
                    format, quality, status, progress_percent, downloaded_bytes,
                    total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                    output_path, error_message, created_at, updated_at
                 FROM downloads
                 ORDER BY created_at DESC",
            )?;
            let rows = stmt
                .query_map([], row_to_job_raw)?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter().map(parse_job_raw).collect()
        })
        .await
    }

    /// Kuyrukta (`queued`) bekleyen işleri FIFO sırasıyla (en eski önce) döndürür.
    pub async fn list_queued_jobs_fifo(&self) -> Result<Vec<DownloadJob>, DbError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT
                    id, url, page_url, title, thumbnail_url, duration_secs,
                    format, quality, status, progress_percent, downloaded_bytes,
                    total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                    output_path, error_message, created_at, updated_at
                 FROM downloads
                 WHERE status = ?1
                 ORDER BY created_at ASC, rowid ASC",
            )?;
            let rows = stmt
                .query_map(params![DownloadStatus::Queued.as_db_str()], row_to_job_raw)?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter().map(parse_job_raw).collect()
        })
        .await
    }

    pub async fn update_job_status(
        &self,
        id: String,
        status: DownloadStatus,
        error_message: Option<String>,
    ) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        let clear_rate = !matches!(status, DownloadStatus::Downloading);
        self.run_blocking(move |conn| {
            let changed = if clear_rate {
                conn.execute(
                    "UPDATE downloads
                     SET status = ?1,
                         error_message = ?2,
                         speed_bytes_per_sec = NULL,
                         eta_secs = NULL,
                         updated_at = ?3
                     WHERE id = ?4",
                    params![status.as_db_str(), error_message, now, id],
                )?
            } else {
                conn.execute(
                    "UPDATE downloads
                     SET status = ?1,
                         error_message = ?2,
                         updated_at = ?3
                     WHERE id = ?4",
                    params![status.as_db_str(), error_message, now, id],
                )?
            };
            Ok(changed > 0)
        })
        .await
    }

    /// İşi yalnızca mevcut durumu `expected` ile eşleşiyorsa atomik olarak `next` durumuna geçirir.
    /// `pause_job` / `cancel_job` / `remove_job` ile `pump_queue` arasındaki yarış koşulunu kapatır.
    pub async fn transition_job_status_if(
        &self,
        id: String,
        expected: DownloadStatus,
        next: DownloadStatus,
        error_message: Option<String>,
    ) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE downloads
                 SET status = ?1,
                     error_message = ?2,
                     speed_bytes_per_sec = NULL,
                     eta_secs = NULL,
                     updated_at = ?3
                 WHERE id = ?4 AND status = ?5",
                params![
                    next.as_db_str(),
                    error_message,
                    now,
                    id,
                    expected.as_db_str(),
                ],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    pub async fn update_job_progress(&self, update: ProgressUpdate) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        let clamped = if update.progress_percent.is_finite() {
            update.progress_percent.clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE downloads
                 SET status = ?1,
                     progress_percent = ?2,
                     downloaded_bytes = ?3,
                     total_bytes = COALESCE(?4, total_bytes),
                     speed_bytes_per_sec = ?5,
                     eta_secs = ?6,
                     updated_at = ?7
                 WHERE id = ?8",
                params![
                    update.status.as_db_str(),
                    clamped,
                    u64_to_sqlite_i64(update.downloaded_bytes),
                    update.total_bytes.map(u64_to_sqlite_i64),
                    update.speed_bytes_per_sec.map(u64_to_sqlite_i64),
                    update.eta_secs.map(u64_to_sqlite_i64),
                    now,
                    update.job_id,
                ],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    pub async fn update_job_metadata(
        &self,
        id: String,
        title: Option<String>,
        thumbnail_url: Option<String>,
        duration_secs: Option<u64>,
    ) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE downloads
                 SET title = COALESCE(?1, title),
                     thumbnail_url = COALESCE(?2, thumbnail_url),
                     duration_secs = COALESCE(?3, duration_secs),
                     updated_at = ?4
                 WHERE id = ?5",
                params![
                    title,
                    thumbnail_url,
                    duration_secs.map(u64_to_sqlite_i64),
                    now,
                    id,
                ],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    /// İşi `Completed` olarak işaretler ve tek transaction içinde `download_history` tablosuna ekler.
    pub async fn mark_job_completed(
        &self,
        id: String,
        output_path: String,
        file_size_bytes: u64,
        history_entry_id: String,
    ) -> Result<Option<DownloadJob>, DbError> {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        self.run_blocking(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

            let existing = {
                let mut stmt = tx.prepare(
                    "SELECT
                        id, url, page_url, title, thumbnail_url, duration_secs,
                        format, quality, status, progress_percent, downloaded_bytes,
                        total_bytes, speed_bytes_per_sec, eta_secs, work_dir,
                        output_path, error_message, created_at, updated_at
                     FROM downloads
                     WHERE id = ?1",
                )?;
                stmt.query_row(params![id], row_to_job_raw).optional()?
            };

            let Some(raw) = existing else {
                return Ok(None);
            };
            let mut job = parse_job_raw(raw)?;

            let final_downloaded = job.downloaded_bytes.max(file_size_bytes);
            let final_total = Some(file_size_bytes.max(final_downloaded));

            tx.execute(
                "UPDATE downloads
                 SET status = ?1,
                     progress_percent = 100.0,
                     downloaded_bytes = ?2,
                     total_bytes = ?3,
                     speed_bytes_per_sec = NULL,
                     eta_secs = NULL,
                     output_path = ?4,
                     error_message = NULL,
                     updated_at = ?5
                 WHERE id = ?6",
                params![
                    DownloadStatus::Completed.as_db_str(),
                    u64_to_sqlite_i64(final_downloaded),
                    final_total.map(u64_to_sqlite_i64),
                    output_path,
                    now_str,
                    job.id,
                ],
            )?;

            let display_title = job
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    Path::new(&output_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("İndirilen Medya")
                        .to_owned()
                });

            tx.execute(
                "INSERT INTO download_history (
                    id, job_id, url, title, thumbnail_url, duration_secs,
                    format, quality, output_path, file_size_bytes, completed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    history_entry_id,
                    job.id,
                    job.url,
                    display_title,
                    job.thumbnail_url,
                    job.duration_secs.map(u64_to_sqlite_i64),
                    job.format.as_db_str(),
                    job.quality.as_db_str(),
                    output_path,
                    u64_to_sqlite_i64(file_size_bytes),
                    now_str,
                ],
            )?;

            tx.commit()?;

            job.status = DownloadStatus::Completed;
            job.progress_percent = 100.0;
            job.downloaded_bytes = final_downloaded;
            job.total_bytes = final_total;
            job.speed_bytes_per_sec = None;
            job.eta_secs = None;
            job.output_path = Some(output_path);
            job.error_message = None;
            job.updated_at = now;
            Ok(Some(job))
        })
        .await
    }

    /// Yeniden deneme (Retry) için işi `Queued` durumuna alır.
    /// `reset_progress == true` (ör. `work_dir` diskte yoksa) yüzde ve indirilen bayt kesinlikle `0`'a sıfırlanır.
    pub async fn prepare_job_for_retry(
        &self,
        id: String,
        reset_progress: bool,
    ) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = if reset_progress {
                conn.execute(
                    "UPDATE downloads
                     SET status = ?1,
                         progress_percent = 0.0,
                         downloaded_bytes = 0,
                         total_bytes = NULL,
                         speed_bytes_per_sec = NULL,
                         eta_secs = NULL,
                         output_path = NULL,
                         error_message = NULL,
                         updated_at = ?2
                     WHERE id = ?3",
                    params![DownloadStatus::Queued.as_db_str(), now, id],
                )?
            } else {
                conn.execute(
                    "UPDATE downloads
                     SET status = ?1,
                         speed_bytes_per_sec = NULL,
                         eta_secs = NULL,
                         error_message = NULL,
                         updated_at = ?2
                     WHERE id = ?3",
                    params![DownloadStatus::Queued.as_db_str(), now, id],
                )?
            };
            Ok(changed > 0)
        })
        .await
    }

    pub async fn delete_job(&self, id: String) -> Result<bool, DbError> {
        self.run_blocking(move |conn| {
            let changed = conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;
            Ok(changed > 0)
        })
        .await
    }

    pub async fn insert_history_entry(&self, entry: DownloadHistoryEntry) -> Result<(), DbError> {
        self.run_blocking(move |conn| {
            conn.execute(
                "INSERT INTO download_history (
                    id, job_id, url, title, thumbnail_url, duration_secs,
                    format, quality, output_path, file_size_bytes, completed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    entry.id,
                    entry.job_id,
                    entry.url,
                    entry.title,
                    entry.thumbnail_url,
                    entry.duration_secs.map(u64_to_sqlite_i64),
                    entry.format.as_db_str(),
                    entry.quality.as_db_str(),
                    entry.output_path,
                    u64_to_sqlite_i64(entry.file_size_bytes),
                    entry.completed_at.to_rfc3339(),
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn list_history(
        &self,
        limit: Option<usize>,
    ) -> Result<Vec<DownloadHistoryEntry>, DbError> {
        self.run_blocking(move |conn| {
            let lim = limit
                .and_then(|v| i64::try_from(v).ok())
                .unwrap_or(500)
                .max(1);
            let mut stmt = conn.prepare(
                "SELECT
                    id, job_id, url, title, thumbnail_url, duration_secs,
                    format, quality, output_path, file_size_bytes, completed_at
                 FROM download_history
                 ORDER BY completed_at DESC
                 LIMIT ?1",
            )?;

            let raw_rows = stmt
                .query_map(params![lim], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, i64>(9)?,
                        r.get::<_, String>(10)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;

            let mut entries = Vec::with_capacity(raw_rows.len());
            for (
                id,
                job_id,
                url,
                title,
                thumbnail_url,
                duration_secs,
                format_str,
                quality_str,
                output_path,
                file_size_bytes,
                completed_str,
            ) in raw_rows
            {
                let format =
                    MediaFormat::from_db_str(&format_str).ok_or(DbError::InvalidRowValue {
                        column: "format",
                        value: format_str,
                    })?;
                let quality =
                    VideoQuality::from_db_str(&quality_str).ok_or(DbError::InvalidRowValue {
                        column: "quality",
                        value: quality_str,
                    })?;
                let completed_at = parse_utc("completed_at", &completed_str)?;

                entries.push(DownloadHistoryEntry {
                    id,
                    job_id,
                    url,
                    title,
                    thumbnail_url,
                    duration_secs: duration_secs.and_then(|v| u64::try_from(v).ok()),
                    format,
                    quality,
                    output_path,
                    file_size_bytes: u64::try_from(file_size_bytes).unwrap_or(0),
                    completed_at,
                });
            }

            Ok(entries)
        })
        .await
    }

    pub async fn delete_history_entry(&self, id: String) -> Result<bool, DbError> {
        self.run_blocking(move |conn| {
            let changed =
                conn.execute("DELETE FROM download_history WHERE id = ?1", params![id])?;
            Ok(changed > 0)
        })
        .await
    }

    pub async fn clear_history(&self) -> Result<usize, DbError> {
        self.run_blocking(move |conn| {
            let changed = conn.execute("DELETE FROM download_history", [])?;
            Ok(changed)
        })
        .await
    }

    pub async fn get_setting(&self, key: String) -> Result<Option<String>, DbError> {
        self.run_blocking(move |conn| {
            conn.query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(DbError::from)
        })
        .await
    }

    pub async fn set_setting(&self, key: String, value: String) -> Result<(), DbError> {
        self.run_blocking(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value)
                 VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn load_settings(
        &self,
        default_download_dir: String,
    ) -> Result<AppSettings, DbError> {
        self.run_blocking(move |conn| {
            let mut settings = AppSettings::with_default_download_dir(default_download_dir);
            let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;

            for pair in rows {
                let (key, value) = pair?;
                match key.as_str() {
                    "theme" => match serde_json::from_str::<ThemeMode>(&value) {
                        Ok(parsed) => settings.theme = parsed,
                        Err(err) => {
                            tracing::warn!("Ayarlarda geçersiz theme değeri yok sayıldı: {err}");
                        }
                    },
                    "download_dir" if !value.trim().is_empty() => {
                        settings.download_dir = value;
                    }
                    "speed_limit" => match serde_json::from_str::<SpeedLimit>(&value) {
                        Ok(parsed) => settings.speed_limit = parsed,
                        Err(err) => {
                            tracing::warn!(
                                "Ayarlarda geçersiz speed_limit değeri yok sayıldı: {err}"
                            );
                        }
                    },
                    "subtitle_mode" => match serde_json::from_str::<SubtitleMode>(&value) {
                        Ok(parsed) => settings.subtitle_mode = parsed,
                        Err(err) => {
                            tracing::warn!(
                                "Ayarlarda geçersiz subtitle_mode değeri yok sayıldı: {err}"
                            );
                        }
                    },
                    _ => {}
                }
            }

            Ok(settings)
        })
        .await
    }

    pub async fn save_settings(&self, settings: AppSettings) -> Result<(), DbError> {
        self.run_blocking(move |conn| {
            let theme = serde_json::to_string(&settings.theme)?;
            let speed_limit = serde_json::to_string(&settings.speed_limit)?;
            let subtitle_mode = serde_json::to_string(&settings.subtitle_mode)?;

            let tx = conn.transaction()?;
            for (key, value) in [
                ("theme", theme),
                ("download_dir", settings.download_dir),
                ("speed_limit", speed_limit),
                ("subtitle_mode", subtitle_mode),
            ] {
                tx.execute(
                    "INSERT INTO settings (key, value)
                     VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn get_tool_metadata(
        &self,
        tool_id: ToolId,
    ) -> Result<Option<ToolMetadata>, DbError> {
        self.run_blocking(move |conn| {
            let row = conn
                .query_row(
                    "SELECT tool_id, version, sha256, installed_path, last_checked_at, updated_at
                     FROM tool_metadata
                     WHERE tool_id = ?1",
                    params![tool_id.as_db_str()],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    },
                )
                .optional()?;

            let Some((id_str, version, sha256, installed_path, last_checked_str, updated_str)) =
                row
            else {
                return Ok(None);
            };

            let parsed_id = ToolId::from_db_str(&id_str).ok_or(DbError::InvalidRowValue {
                column: "tool_id",
                value: id_str,
            })?;
            let last_checked_at = last_checked_str
                .map(|s| parse_utc("last_checked_at", &s))
                .transpose()?;
            let updated_at = parse_utc("updated_at", &updated_str)?;

            Ok(Some(ToolMetadata {
                tool_id: parsed_id,
                version,
                sha256,
                installed_path,
                last_checked_at,
                updated_at,
            }))
        })
        .await
    }

    pub async fn upsert_tool_metadata(&self, meta: ToolMetadata) -> Result<(), DbError> {
        self.run_blocking(move |conn| {
            conn.execute(
                "INSERT INTO tool_metadata (
                    tool_id, version, sha256, installed_path, last_checked_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(tool_id) DO UPDATE SET
                    version = excluded.version,
                    sha256 = excluded.sha256,
                    installed_path = excluded.installed_path,
                    last_checked_at = excluded.last_checked_at,
                    updated_at = excluded.updated_at",
                params![
                    meta.tool_id.as_db_str(),
                    meta.version,
                    meta.sha256,
                    meta.installed_path,
                    meta.last_checked_at.map(|dt| dt.to_rfc3339()),
                    meta.updated_at.to_rfc3339(),
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Tarayıcı köprüsünden gelen bir isteği `bridge_inbox` tablosuna `pending` olarak kaydeder.
    pub async fn enqueue_bridge_inbox_item(
        &self,
        payload: BridgeDownloadPayload,
    ) -> Result<BridgeInboxItem, DbError> {
        let normalized = payload.normalized();
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let now_str = now.to_rfc3339();

        let item = BridgeInboxItem {
            id: id.clone(),
            url: normalized.url,
            page_url: normalized.page_url,
            title: normalized.title,
            format: normalized.format,
            quality: normalized.quality,
            headers: normalized.headers,
            base_url: normalized.base_url,
            inline_manifest: normalized.inline_manifest,
            status: BridgeInboxStatus::Pending,
            job_id: None,
            error_message: None,
            created_at: now,
            processed_at: None,
        };

        let item_for_db = item.clone();
        self.run_blocking(move |conn| {
            let headers_json = if item_for_db.headers.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&item_for_db.headers)?)
            };
            let inline_manifest_json = item_for_db
                .inline_manifest
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;

            conn.execute(
                "INSERT INTO bridge_inbox (
                    id, url, page_url, title, format, quality,
                    headers_json, base_url, inline_manifest_json,
                    status, job_id, error_message, created_at, processed_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9,
                    ?10, NULL, NULL, ?11, NULL
                 )",
                params![
                    item_for_db.id,
                    item_for_db.url,
                    item_for_db.page_url,
                    item_for_db.title,
                    item_for_db.format.as_db_str(),
                    item_for_db.quality.as_db_str(),
                    headers_json,
                    item_for_db.base_url,
                    inline_manifest_json,
                    BridgeInboxStatus::Pending.as_db_str(),
                    now_str,
                ],
            )?;
            Ok(())
        })
        .await?;

        Ok(item)
    }

    pub async fn get_bridge_inbox_item(
        &self,
        id: String,
    ) -> Result<Option<BridgeInboxItem>, DbError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT
                    id, url, page_url, title, format, quality,
                    headers_json, base_url, inline_manifest_json,
                    status, job_id, error_message, created_at, processed_at
                 FROM bridge_inbox
                 WHERE id = ?1",
            )?;
            let row = stmt
                .query_row(params![id], row_to_bridge_inbox_raw)
                .optional()?;
            row.map(parse_bridge_inbox_raw).transpose()
        })
        .await
    }

    pub async fn list_bridge_inbox_items(
        &self,
        status: Option<BridgeInboxStatus>,
    ) -> Result<Vec<BridgeInboxItem>, DbError> {
        self.run_blocking(move |conn| {
            let raw_rows = if let Some(filter) = status {
                let mut stmt = conn.prepare(
                    "SELECT
                        id, url, page_url, title, format, quality,
                        headers_json, base_url, inline_manifest_json,
                        status, job_id, error_message, created_at, processed_at
                     FROM bridge_inbox
                     WHERE status = ?1
                     ORDER BY created_at ASC, rowid ASC",
                )?;
                stmt.query_map(params![filter.as_db_str()], row_to_bridge_inbox_raw)?
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                let mut stmt = conn.prepare(
                    "SELECT
                        id, url, page_url, title, format, quality,
                        headers_json, base_url, inline_manifest_json,
                        status, job_id, error_message, created_at, processed_at
                     FROM bridge_inbox
                     ORDER BY created_at ASC, rowid ASC",
                )?;
                stmt.query_map([], row_to_bridge_inbox_raw)?
                    .collect::<Result<Vec<_>, _>>()?
            };
            raw_rows.into_iter().map(parse_bridge_inbox_raw).collect()
        })
        .await
    }

    pub async fn count_pending_bridge_inbox_items(&self) -> Result<usize, DbError> {
        self.run_blocking(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM bridge_inbox WHERE status = ?1",
                params![BridgeInboxStatus::Pending.as_db_str()],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(count).unwrap_or(0))
        })
        .await
    }

    /// Bekleyen (`pending`) tüm `bridge_inbox` öğelerini tek bir `IMMEDIATE` transaction içinde
    /// atomik olarak `processing` durumuna alıp FIFO sırasıyla döndürür (çifte kuyruğa almayı önler).
    /// Bozuk/ayrıştırılamayan tekil satırlar diğer geçerli satırları bloklamadan `failed` işaretlenir.
    pub async fn claim_pending_bridge_inbox_items(&self) -> Result<Vec<BridgeInboxItem>, DbError> {
        let now_str = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let raw_rows = {
                let mut stmt = tx.prepare(
                    "SELECT
                        id, url, page_url, title, format, quality,
                        headers_json, base_url, inline_manifest_json,
                        status, job_id, error_message, created_at, processed_at
                     FROM bridge_inbox
                     WHERE status = ?1
                     ORDER BY created_at ASC, rowid ASC",
                )?;
                stmt.query_map(
                    params![BridgeInboxStatus::Pending.as_db_str()],
                    row_to_bridge_inbox_raw,
                )?
                .collect::<Result<Vec<_>, _>>()?
            };

            let mut items = Vec::with_capacity(raw_rows.len());
            for raw in raw_rows {
                let raw_id = raw.id.clone();
                match parse_bridge_inbox_raw(raw) {
                    Ok(mut item) => {
                        tx.execute(
                            "UPDATE bridge_inbox SET status = ?1 WHERE id = ?2",
                            params![BridgeInboxStatus::Processing.as_db_str(), item.id],
                        )?;
                        item.status = BridgeInboxStatus::Processing;
                        items.push(item);
                    }
                    Err(err) => {
                        tx.execute(
                            "UPDATE bridge_inbox
                             SET status = ?1,
                                 error_message = ?2,
                                 processed_at = ?3
                             WHERE id = ?4",
                            params![
                                BridgeInboxStatus::Failed.as_db_str(),
                                err.to_string(),
                                now_str,
                                raw_id,
                            ],
                        )?;
                    }
                }
            }

            tx.commit()?;
            Ok(items)
        })
        .await
    }

    /// Bekleyen (`pending`) en eski geçerli tek bir `bridge_inbox` öğesini atomik olarak
    /// `processing` durumuna alıp döndürür; bozuk satırları `failed` işaretleyip atlar.
    pub async fn claim_next_pending_bridge_inbox_item(
        &self,
    ) -> Result<Option<BridgeInboxItem>, DbError> {
        let now_str = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let raw_rows = {
                let mut stmt = tx.prepare(
                    "SELECT
                        id, url, page_url, title, format, quality,
                        headers_json, base_url, inline_manifest_json,
                        status, job_id, error_message, created_at, processed_at
                     FROM bridge_inbox
                     WHERE status = ?1
                     ORDER BY created_at ASC, rowid ASC",
                )?;
                stmt.query_map(
                    params![BridgeInboxStatus::Pending.as_db_str()],
                    row_to_bridge_inbox_raw,
                )?
                .collect::<Result<Vec<_>, _>>()?
            };

            let mut claimed = None;
            for raw in raw_rows {
                let raw_id = raw.id.clone();
                match parse_bridge_inbox_raw(raw) {
                    Ok(mut item) => {
                        tx.execute(
                            "UPDATE bridge_inbox SET status = ?1 WHERE id = ?2",
                            params![BridgeInboxStatus::Processing.as_db_str(), item.id],
                        )?;
                        item.status = BridgeInboxStatus::Processing;
                        claimed = Some(item);
                        break;
                    }
                    Err(err) => {
                        tx.execute(
                            "UPDATE bridge_inbox
                             SET status = ?1,
                                 error_message = ?2,
                                 processed_at = ?3
                             WHERE id = ?4",
                            params![
                                BridgeInboxStatus::Failed.as_db_str(),
                                err.to_string(),
                                now_str,
                                raw_id,
                            ],
                        )?;
                    }
                }
            }

            tx.commit()?;
            Ok(claimed)
        })
        .await
    }

    pub async fn mark_bridge_inbox_processed(
        &self,
        id: String,
        job_id: String,
    ) -> Result<bool, DbError> {
        let now_str = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE bridge_inbox
                 SET status = ?1,
                     job_id = ?2,
                     error_message = NULL,
                     processed_at = ?3
                 WHERE id = ?4",
                params![
                    BridgeInboxStatus::Processed.as_db_str(),
                    job_id,
                    now_str,
                    id
                ],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    pub async fn mark_bridge_inbox_failed(
        &self,
        id: String,
        error_message: String,
    ) -> Result<bool, DbError> {
        let now_str = Utc::now().to_rfc3339();
        self.run_blocking(move |conn| {
            let changed = conn.execute(
                "UPDATE bridge_inbox
                 SET status = ?1,
                     error_message = ?2,
                     processed_at = ?3
                 WHERE id = ?4",
                params![
                    BridgeInboxStatus::Failed.as_db_str(),
                    error_message,
                    now_str,
                    id
                ],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    /// Uygulama açılışında `processing` durumunda kalmış `bridge_inbox` kayıtlarını
    /// tekrar `pending` yaparak kayıp olmasını engeller.
    pub async fn recover_stale_bridge_inbox_items(&self) -> Result<usize, DbError> {
        self.run_blocking(|conn| {
            let changed = conn.execute(
                "UPDATE bridge_inbox
                 SET status = ?1
                 WHERE status = ?2",
                params![
                    BridgeInboxStatus::Pending.as_db_str(),
                    BridgeInboxStatus::Processing.as_db_str(),
                ],
            )?;
            Ok(changed)
        })
        .await
    }

    /// Test ve denetim için geçerli SQLite `journal_mode` değerini döndürür.
    pub async fn journal_mode(&self) -> Result<String, DbError> {
        self.run_blocking(|conn| {
            let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            Ok(mode)
        })
        .await
    }

    /// Test ve denetim için geçerli SQLite `busy_timeout` (ms) değerini döndürür.
    pub async fn busy_timeout_ms(&self) -> Result<i64, DbError> {
        self.run_blocking(|conn| {
            let timeout: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
            Ok(timeout)
        })
        .await
    }
}

fn configure_connection(conn: &Connection) -> Result<(), DbError> {
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;",
    )?;
    Ok(())
}

fn u64_to_sqlite_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, DbError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.iter().any(|name| name == column))
}

fn run_migrations(conn: &mut Connection) -> Result<(), DbError> {
    let initial_version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if initial_version >= CURRENT_SCHEMA_VERSION {
        return Ok(());
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;

    if version < 1 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS downloads (
                 id TEXT PRIMARY KEY,
                 url TEXT NOT NULL,
                 page_url TEXT,
                 title TEXT,
                 thumbnail_url TEXT,
                 duration_secs INTEGER,
                 format TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 status TEXT NOT NULL,
                 progress_percent REAL NOT NULL DEFAULT 0.0,
                 downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                 total_bytes INTEGER,
                 speed_bytes_per_sec INTEGER,
                 eta_secs INTEGER,
                 work_dir TEXT NOT NULL,
                 output_path TEXT,
                 error_message TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 base_url TEXT,
                 headers_json TEXT,
                 manifest_rel_path TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_downloads_created_at
                 ON downloads(created_at DESC);
             CREATE INDEX IF NOT EXISTS idx_downloads_status_created
                 ON downloads(status, created_at ASC);

             CREATE TABLE IF NOT EXISTS download_history (
                 id TEXT PRIMARY KEY,
                 job_id TEXT NOT NULL,
                 url TEXT NOT NULL,
                 title TEXT NOT NULL,
                 thumbnail_url TEXT,
                 duration_secs INTEGER,
                 format TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 output_path TEXT NOT NULL,
                 file_size_bytes INTEGER NOT NULL DEFAULT 0,
                 completed_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_download_history_completed_at
                 ON download_history(completed_at DESC);

             CREATE TABLE IF NOT EXISTS settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS tool_metadata (
                 tool_id TEXT PRIMARY KEY,
                 version TEXT,
                 sha256 TEXT,
                 installed_path TEXT,
                 last_checked_at TEXT,
                 updated_at TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS bridge_inbox (
                 id TEXT PRIMARY KEY,
                 url TEXT NOT NULL,
                 page_url TEXT,
                 title TEXT,
                 format TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 headers_json TEXT,
                 base_url TEXT,
                 inline_manifest_json TEXT,
                 status TEXT NOT NULL DEFAULT 'pending',
                 job_id TEXT,
                 error_message TEXT,
                 created_at TEXT NOT NULL,
                 processed_at TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_bridge_inbox_status_created
                 ON bridge_inbox(status, created_at ASC);

             PRAGMA user_version = 3;",
        )?;
        tx.commit()?;
        return Ok(());
    }

    if version < 2 {
        if !table_has_column(&tx, "downloads", "base_url")? {
            tx.execute("ALTER TABLE downloads ADD COLUMN base_url TEXT", [])?;
        }
        if !table_has_column(&tx, "downloads", "headers_json")? {
            tx.execute("ALTER TABLE downloads ADD COLUMN headers_json TEXT", [])?;
        }
        if !table_has_column(&tx, "downloads", "manifest_rel_path")? {
            tx.execute(
                "ALTER TABLE downloads ADD COLUMN manifest_rel_path TEXT",
                [],
            )?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_downloads_status_created
                 ON downloads(status, created_at ASC);

             CREATE TABLE IF NOT EXISTS download_history (
                 id TEXT PRIMARY KEY,
                 job_id TEXT NOT NULL,
                 url TEXT NOT NULL,
                 title TEXT NOT NULL,
                 thumbnail_url TEXT,
                 duration_secs INTEGER,
                 format TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 output_path TEXT NOT NULL,
                 file_size_bytes INTEGER NOT NULL DEFAULT 0,
                 completed_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_download_history_completed_at
                 ON download_history(completed_at DESC);

             PRAGMA user_version = 2;",
        )?;
    }

    if version < CURRENT_SCHEMA_VERSION {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS bridge_inbox (
                 id TEXT PRIMARY KEY,
                 url TEXT NOT NULL,
                 page_url TEXT,
                 title TEXT,
                 format TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 headers_json TEXT,
                 base_url TEXT,
                 inline_manifest_json TEXT,
                 status TEXT NOT NULL DEFAULT 'pending',
                 job_id TEXT,
                 error_message TEXT,
                 created_at TEXT NOT NULL,
                 processed_at TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_bridge_inbox_status_created
                 ON bridge_inbox(status, created_at ASC);

             PRAGMA user_version = 3;",
        )?;
    }

    tx.commit()?;
    Ok(())
}

struct RawJobRow {
    id: String,
    url: String,
    page_url: Option<String>,
    title: Option<String>,
    thumbnail_url: Option<String>,
    duration_secs: Option<i64>,
    format: String,
    quality: String,
    status: String,
    progress_percent: f64,
    downloaded_bytes: i64,
    total_bytes: Option<i64>,
    speed_bytes_per_sec: Option<i64>,
    eta_secs: Option<i64>,
    work_dir: String,
    output_path: Option<String>,
    error_message: Option<String>,
    created_at: String,
    updated_at: String,
}

fn row_to_job_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawJobRow> {
    Ok(RawJobRow {
        id: row.get(0)?,
        url: row.get(1)?,
        page_url: row.get(2)?,
        title: row.get(3)?,
        thumbnail_url: row.get(4)?,
        duration_secs: row.get(5)?,
        format: row.get(6)?,
        quality: row.get(7)?,
        status: row.get(8)?,
        progress_percent: row.get(9)?,
        downloaded_bytes: row.get(10)?,
        total_bytes: row.get(11)?,
        speed_bytes_per_sec: row.get(12)?,
        eta_secs: row.get(13)?,
        work_dir: row.get(14)?,
        output_path: row.get(15)?,
        error_message: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

fn parse_job_raw(raw: RawJobRow) -> Result<DownloadJob, DbError> {
    let format = MediaFormat::from_db_str(&raw.format).ok_or(DbError::InvalidRowValue {
        column: "format",
        value: raw.format,
    })?;
    let quality = VideoQuality::from_db_str(&raw.quality).ok_or(DbError::InvalidRowValue {
        column: "quality",
        value: raw.quality,
    })?;
    let status = DownloadStatus::from_db_str(&raw.status).ok_or(DbError::InvalidRowValue {
        column: "status",
        value: raw.status,
    })?;
    let created_at = parse_utc("created_at", &raw.created_at)?;
    let updated_at = parse_utc("updated_at", &raw.updated_at)?;

    Ok(DownloadJob {
        id: raw.id,
        url: raw.url,
        page_url: raw.page_url,
        title: raw.title,
        thumbnail_url: raw.thumbnail_url,
        duration_secs: raw.duration_secs.and_then(|v| u64::try_from(v).ok()),
        format,
        quality,
        status,
        progress_percent: raw.progress_percent,
        downloaded_bytes: u64::try_from(raw.downloaded_bytes).unwrap_or(0),
        total_bytes: raw.total_bytes.and_then(|v| u64::try_from(v).ok()),
        speed_bytes_per_sec: raw.speed_bytes_per_sec.and_then(|v| u64::try_from(v).ok()),
        eta_secs: raw.eta_secs.and_then(|v| u64::try_from(v).ok()),
        work_dir: raw.work_dir,
        output_path: raw.output_path,
        error_message: raw.error_message,
        created_at,
        updated_at,
    })
}

struct RawBridgeInboxRow {
    id: String,
    url: String,
    page_url: Option<String>,
    title: Option<String>,
    format: String,
    quality: String,
    headers_json: Option<String>,
    base_url: Option<String>,
    inline_manifest_json: Option<String>,
    status: String,
    job_id: Option<String>,
    error_message: Option<String>,
    created_at: String,
    processed_at: Option<String>,
}

fn row_to_bridge_inbox_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawBridgeInboxRow> {
    Ok(RawBridgeInboxRow {
        id: row.get(0)?,
        url: row.get(1)?,
        page_url: row.get(2)?,
        title: row.get(3)?,
        format: row.get(4)?,
        quality: row.get(5)?,
        headers_json: row.get(6)?,
        base_url: row.get(7)?,
        inline_manifest_json: row.get(8)?,
        status: row.get(9)?,
        job_id: row.get(10)?,
        error_message: row.get(11)?,
        created_at: row.get(12)?,
        processed_at: row.get(13)?,
    })
}

fn parse_bridge_inbox_raw(raw: RawBridgeInboxRow) -> Result<BridgeInboxItem, DbError> {
    let format = MediaFormat::from_db_str(&raw.format).ok_or(DbError::InvalidRowValue {
        column: "format",
        value: raw.format,
    })?;
    let quality = VideoQuality::from_db_str(&raw.quality).ok_or(DbError::InvalidRowValue {
        column: "quality",
        value: raw.quality,
    })?;
    let status = BridgeInboxStatus::from_db_str(&raw.status).ok_or(DbError::InvalidRowValue {
        column: "status",
        value: raw.status,
    })?;
    let headers = match raw.headers_json {
        Some(json) if !json.trim().is_empty() => {
            serde_json::from_str::<Vec<(String, String)>>(&json)?
        }
        _ => Vec::new(),
    };
    let inline_manifest = match raw.inline_manifest_json {
        Some(json) if !json.trim().is_empty() => {
            Some(serde_json::from_str::<InlineManifest>(&json)?)
        }
        _ => None,
    };
    let created_at = parse_utc("created_at", &raw.created_at)?;
    let processed_at = raw
        .processed_at
        .map(|s| parse_utc("processed_at", &s))
        .transpose()?;

    Ok(BridgeInboxItem {
        id: raw.id,
        url: raw.url,
        page_url: raw.page_url,
        title: raw.title,
        format,
        quality,
        headers,
        base_url: raw.base_url,
        inline_manifest,
        status,
        job_id: raw.job_id,
        error_message: raw.error_message,
        created_at,
        processed_at,
    })
}

fn parse_utc(column: &'static str, value: &str) -> Result<DateTime<Utc>, DbError> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| DbError::InvalidRowValue {
            column,
            value: value.to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(id: &str, status: DownloadStatus, work_dir: &Path) -> DownloadJob {
        let now = Utc::now();
        DownloadJob {
            id: id.to_owned(),
            url: "https://example.com/video".to_owned(),
            page_url: None,
            title: Some("Örnek Video".to_owned()),
            thumbnail_url: None,
            duration_secs: Some(120),
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::P1080,
            status,
            progress_percent: 42.5,
            downloaded_bytes: 1_024_000,
            total_bytes: Some(2_400_000),
            speed_bytes_per_sec: Some(500_000),
            eta_secs: Some(3),
            work_dir: work_dir.to_string_lossy().into_owned(),
            output_path: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn wal_mode_busy_timeout_and_startup_recovery_preserve_work_dirs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("damla.db");
        let work_downloading = tmp.path().join("work").join("job-downloading");
        let work_merging = tmp.path().join("work").join("job-merging");
        let work_preparing = tmp.path().join("work").join("job-preparing");
        let work_queued = tmp.path().join("work").join("job-queued");
        let work_completed = tmp.path().join("work").join("job-completed");

        for dir in [
            &work_downloading,
            &work_merging,
            &work_preparing,
            &work_queued,
            &work_completed,
        ] {
            std::fs::create_dir_all(dir).expect("work_dir oluşturulmalı");
            std::fs::write(dir.join("part.bin"), b"partial").expect("part dosyası yazılmalı");
        }

        let db = Database::open(&db_path).await.expect("db açılmalı");
        assert_eq!(
            db.journal_mode()
                .await
                .expect("journal_mode")
                .to_lowercase(),
            "wal"
        );
        assert_eq!(db.busy_timeout_ms().await.expect("busy_timeout"), 5000);

        db.insert_job(sample_job(
            "job-downloading",
            DownloadStatus::Downloading,
            &work_downloading,
        ))
        .await
        .expect("insert");
        db.insert_job(sample_job(
            "job-merging",
            DownloadStatus::Merging,
            &work_merging,
        ))
        .await
        .expect("insert");
        db.insert_job(sample_job(
            "job-preparing",
            DownloadStatus::Preparing,
            &work_preparing,
        ))
        .await
        .expect("insert");
        db.insert_job(sample_job(
            "job-queued",
            DownloadStatus::Queued,
            &work_queued,
        ))
        .await
        .expect("insert");
        db.insert_job(sample_job(
            "job-completed",
            DownloadStatus::Completed,
            &work_completed,
        ))
        .await
        .expect("insert");

        drop(db);

        let (reopened, recovered) = Database::open_and_recover(&db_path)
            .await
            .expect("open_and_recover");
        assert_eq!(recovered, 3);

        for id in ["job-downloading", "job-merging", "job-preparing"] {
            let job = reopened
                .get_job(id.to_owned())
                .await
                .expect("get_job")
                .expect("kayıt bulunmalı");
            assert_eq!(job.status, DownloadStatus::Paused);
            assert!(job.speed_bytes_per_sec.is_none());
            assert!(job.eta_secs.is_none());
            assert!(Path::new(&job.work_dir).join("part.bin").exists());
        }

        assert_eq!(
            reopened
                .get_job("job-queued".to_owned())
                .await
                .expect("get")
                .expect("exists")
                .status,
            DownloadStatus::Queued
        );
        assert_eq!(
            reopened
                .get_job("job-completed".to_owned())
                .await
                .expect("get")
                .expect("exists")
                .status,
            DownloadStatus::Completed
        );
    }

    #[tokio::test]
    async fn completion_records_history_and_retry_resets_progress_when_requested() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db = Database::open(tmp.path().join("damla.db"))
            .await
            .expect("db açılmalı");

        let work = tmp.path().join("work").join("j1");
        db.insert_job_with_context(
            sample_job("j1", DownloadStatus::Downloading, &work),
            JobExecutionContext {
                base_url: Some("https://cdn.example.com/hls/".to_owned()),
                headers: vec![("Referer".to_owned(), "https://example.com".to_owned())],
                manifest_rel_path: Some("input.m3u8".to_owned()),
            },
        )
        .await
        .expect("insert_job_with_context");

        let ctx = db
            .get_job_context("j1".to_owned())
            .await
            .expect("ctx")
            .expect("some");
        assert_eq!(
            ctx.base_url.as_deref(),
            Some("https://cdn.example.com/hls/")
        );
        assert_eq!(ctx.headers.len(), 1);
        assert_eq!(ctx.manifest_rel_path.as_deref(), Some("input.m3u8"));

        let completed = db
            .mark_job_completed(
                "j1".to_owned(),
                "/downloads/Ornek.mp4".to_owned(),
                4_500_000,
                "hist-1".to_owned(),
            )
            .await
            .expect("mark_job_completed")
            .expect("job");
        assert_eq!(completed.status, DownloadStatus::Completed);
        assert!((completed.progress_percent - 100.0).abs() < f64::EPSILON);

        let history = db.list_history(Some(10)).await.expect("list_history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].job_id, "j1");
        assert_eq!(history[0].output_path, "/downloads/Ornek.mp4");
        assert_eq!(history[0].file_size_bytes, 4_500_000);

        // Retry with reset_progress = true
        db.prepare_job_for_retry("j1".to_owned(), true)
            .await
            .expect("retry");
        let after_retry = db
            .get_job("j1".to_owned())
            .await
            .expect("get")
            .expect("some");
        assert_eq!(after_retry.status, DownloadStatus::Queued);
        assert!((after_retry.progress_percent - 0.0).abs() < f64::EPSILON);
        assert_eq!(after_retry.downloaded_bytes, 0);
        assert_eq!(after_retry.total_bytes, None);

        assert!(
            db.delete_history_entry("hist-1".to_owned())
                .await
                .expect("del")
        );
        assert!(db.list_history(None).await.expect("empty").is_empty());
    }

    #[tokio::test]
    async fn v1_database_migrates_cleanly_to_v2() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("v1.db");

        // Eski Faz A1 v1 şemasını elle oluştur.
        {
            let conn = Connection::open(&db_path).expect("open raw");
            conn.execute_batch(
                "CREATE TABLE downloads (
                     id TEXT PRIMARY KEY,
                     url TEXT NOT NULL,
                     page_url TEXT,
                     title TEXT,
                     thumbnail_url TEXT,
                     duration_secs INTEGER,
                     format TEXT NOT NULL,
                     quality TEXT NOT NULL,
                     status TEXT NOT NULL,
                     progress_percent REAL NOT NULL DEFAULT 0.0,
                     downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                     total_bytes INTEGER,
                     speed_bytes_per_sec INTEGER,
                     eta_secs INTEGER,
                     work_dir TEXT NOT NULL,
                     output_path TEXT,
                     error_message TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL
                 );
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE tool_metadata (
                     tool_id TEXT PRIMARY KEY,
                     version TEXT,
                     sha256 TEXT,
                     installed_path TEXT,
                     last_checked_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 1;",
            )
            .expect("v1 schema");
        }

        let db = Database::open(&db_path).await.expect("migrate v1 -> v2");
        let work = tmp.path().join("work").join("migrated");
        db.insert_job(sample_job("m1", DownloadStatus::Queued, &work))
            .await
            .expect("insert after migration");
        let completed = db
            .mark_job_completed(
                "m1".to_owned(),
                "/tmp/out.mp4".to_owned(),
                1234,
                "h-m1".to_owned(),
            )
            .await
            .expect("complete after migration");
        assert!(completed.is_some());
        assert_eq!(db.list_history(None).await.expect("hist").len(), 1);
    }

    #[tokio::test]
    async fn settings_and_tool_metadata_roundtrip_on_blocking_pool() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db = Database::open(tmp.path().join("damla.db"))
            .await
            .expect("db açılmalı");

        let custom = AppSettings {
            theme: ThemeMode::Dark,
            download_dir: "/tmp/damla-dl".to_owned(),
            speed_limit: SpeedLimit::Mbps5,
            subtitle_mode: SubtitleMode::AutoTrEn,
        };
        db.save_settings(custom.clone()).await.expect("save");
        let loaded = db
            .load_settings("/fallback".to_owned())
            .await
            .expect("load");
        assert_eq!(loaded, custom);

        let now = Utc::now();
        let meta = ToolMetadata {
            tool_id: ToolId::YtDlp,
            version: Some("2026.12.01".to_owned()),
            sha256: Some("a".repeat(64)),
            installed_path: Some("/home/user/.local/share/damla/bin/yt-dlp".to_owned()),
            last_checked_at: Some(now),
            updated_at: now,
        };
        db.upsert_tool_metadata(meta.clone()).await.expect("upsert");
        let got = db
            .get_tool_metadata(ToolId::YtDlp)
            .await
            .expect("get")
            .expect("some");
        assert_eq!(got.version, meta.version);
        assert_eq!(got.sha256, meta.sha256);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sqlite_operations_run_on_blocking_pool_not_worker_thread() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let caller_thread = std::thread::current().id();
        let db = Database::open(tmp.path().join("damla.db"))
            .await
            .expect("db açılmalı");

        let db_thread = db
            .run_blocking(|_conn| Ok(std::thread::current().id()))
            .await
            .expect("run_blocking");

        assert_ne!(
            caller_thread, db_thread,
            "SQLite işlemi Tokio worker thread'i yerine spawn_blocking havuzunda çalışmalıdır"
        );
    }

    #[tokio::test]
    async fn bridge_inbox_enqueue_atomic_claim_process_fail_and_roundtrip() {
        use crate::models::ManifestKind;

        let tmp = tempfile::tempdir().expect("tempdir");
        let db = Database::open(tmp.path().join("damla.db"))
            .await
            .expect("db açılmalı");

        let payload = BridgeDownloadPayload {
            url: "blob:https://player.example.com/abc-123".to_owned(),
            page_url: Some("https://site.example.com/watch/1".to_owned()),
            title: Some("Köprü Videosu".to_owned()),
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::P1080,
            headers: vec![
                ("Referer".to_owned(), "https://site.example.com/".to_owned()),
                ("Cookie".to_owned(), "sid=topsecret".to_owned()),
            ],
            base_url: Some("https://cdn.example.com/live/".to_owned()),
            inline_manifest: Some(InlineManifest {
                content: "#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n".to_owned(),
                kind: ManifestKind::M3u8,
                base_url: Some("https://cdn.example.com/live/".to_owned()),
            }),
        };

        let inserted = db
            .enqueue_bridge_inbox_item(payload)
            .await
            .expect("enqueue bridge inbox");
        assert_eq!(inserted.status, BridgeInboxStatus::Pending);
        assert_eq!(
            db.count_pending_bridge_inbox_items().await.expect("count"),
            1
        );

        let claimed = db
            .claim_pending_bridge_inbox_items()
            .await
            .expect("claim 1");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, inserted.id);
        assert_eq!(claimed[0].status, BridgeInboxStatus::Processing);
        assert_eq!(
            claimed[0].page_url.as_deref(),
            Some("https://site.example.com/watch/1")
        );
        assert_eq!(claimed[0].headers.len(), 2);
        assert_eq!(
            claimed[0]
                .inline_manifest
                .as_ref()
                .map(|m| m.content.as_str()),
            Some("#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n")
        );

        // İkinci atomik claim boş dönmeli (çifte işleme yok).
        let second_claim = db
            .claim_pending_bridge_inbox_items()
            .await
            .expect("claim 2");
        assert!(second_claim.is_empty());

        assert!(
            db.mark_bridge_inbox_processed(inserted.id.clone(), "job-42".to_owned())
                .await
                .expect("processed")
        );
        let stored = db
            .get_bridge_inbox_item(inserted.id.clone())
            .await
            .expect("get")
            .expect("exists");
        assert_eq!(stored.status, BridgeInboxStatus::Processed);
        assert_eq!(stored.job_id.as_deref(), Some("job-42"));
        assert!(stored.processed_at.is_some());

        // Başarısız işaretleme akışı.
        let second = db
            .enqueue_bridge_inbox_item(BridgeDownloadPayload::simple(
                "https://example.com/broken.mp4",
            ))
            .await
            .expect("enqueue 2");
        let _ = db.claim_pending_bridge_inbox_items().await.expect("claim");
        assert!(
            db.mark_bridge_inbox_failed(second.id.clone(), "geçersiz akış".to_owned())
                .await
                .expect("fail")
        );
        let failed = db
            .get_bridge_inbox_item(second.id)
            .await
            .expect("get")
            .expect("exists");
        assert_eq!(failed.status, BridgeInboxStatus::Failed);
        assert_eq!(failed.error_message.as_deref(), Some("geçersiz akış"));
    }

    #[tokio::test]
    async fn bridge_inbox_stale_processing_items_recover_on_open_and_recover() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("damla.db");
        let db = Database::open(&db_path).await.expect("open");

        let item = db
            .enqueue_bridge_inbox_item(BridgeDownloadPayload::simple("https://example.com/a.mp4"))
            .await
            .expect("enqueue");
        let claimed = db.claim_pending_bridge_inbox_items().await.expect("claim");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].status, BridgeInboxStatus::Processing);
        drop(db);

        let (reopened, recovered_jobs) = Database::open_and_recover(&db_path)
            .await
            .expect("open_and_recover");
        assert_eq!(recovered_jobs, 0);
        let restored = reopened
            .get_bridge_inbox_item(item.id)
            .await
            .expect("get")
            .expect("exists");
        assert_eq!(restored.status, BridgeInboxStatus::Pending);
    }

    #[tokio::test]
    async fn v2_database_migrates_cleanly_to_v3_with_bridge_inbox() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("v2.db");

        {
            let conn = Connection::open(&db_path).expect("open raw");
            conn.execute_batch(
                "CREATE TABLE downloads (
                     id TEXT PRIMARY KEY,
                     url TEXT NOT NULL,
                     page_url TEXT,
                     title TEXT,
                     thumbnail_url TEXT,
                     duration_secs INTEGER,
                     format TEXT NOT NULL,
                     quality TEXT NOT NULL,
                     status TEXT NOT NULL,
                     progress_percent REAL NOT NULL DEFAULT 0.0,
                     downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                     total_bytes INTEGER,
                     speed_bytes_per_sec INTEGER,
                     eta_secs INTEGER,
                     work_dir TEXT NOT NULL,
                     output_path TEXT,
                     error_message TEXT,
                     created_at TEXT NOT NULL,
                     updated_at TEXT NOT NULL,
                     base_url TEXT,
                     headers_json TEXT,
                     manifest_rel_path TEXT
                 );
                 CREATE TABLE download_history (
                     id TEXT PRIMARY KEY,
                     job_id TEXT NOT NULL,
                     url TEXT NOT NULL,
                     title TEXT NOT NULL,
                     thumbnail_url TEXT,
                     duration_secs INTEGER,
                     format TEXT NOT NULL,
                     quality TEXT NOT NULL,
                     output_path TEXT NOT NULL,
                     file_size_bytes INTEGER NOT NULL DEFAULT 0,
                     completed_at TEXT NOT NULL
                 );
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE tool_metadata (
                     tool_id TEXT PRIMARY KEY,
                     version TEXT,
                     sha256 TEXT,
                     installed_path TEXT,
                     last_checked_at TEXT,
                     updated_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 2;",
            )
            .expect("v2 schema");
        }

        let db = Database::open(&db_path).await.expect("migrate v2 -> v3");
        let item = db
            .enqueue_bridge_inbox_item(BridgeDownloadPayload::simple(
                "https://example.com/migrated.m3u8",
            ))
            .await
            .expect("insert into migrated bridge_inbox");
        assert_eq!(item.status, BridgeInboxStatus::Pending);
        assert_eq!(
            db.list_bridge_inbox_items(Some(BridgeInboxStatus::Pending))
                .await
                .expect("list")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn malformed_pending_bridge_inbox_row_does_not_block_valid_items() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("poison_inbox.db");
        let db = Database::open(&db_path).await.expect("open db");

        // Doğrudan bozuk `headers_json` ile bir `pending` satır yerleştir.
        {
            let conn = Connection::open(&db_path).expect("raw conn");
            conn.execute(
                "INSERT INTO bridge_inbox (
                    id, url, format, quality, headers_json, status, created_at
                ) VALUES ('poison-1', 'https://example.com/bad', 'video_mp4', 'best', '{not-json', 'pending', '2026-01-01T00:00:00Z')",
                [],
            )
            .expect("insert poison");
        }

        let valid = db
            .enqueue_bridge_inbox_item(BridgeDownloadPayload::simple(
                "https://example.com/good.m3u8",
            ))
            .await
            .expect("enqueue valid");

        let claimed = db
            .claim_next_pending_bridge_inbox_item()
            .await
            .expect("claim next")
            .expect("valid item must be claimed");
        assert_eq!(claimed.id, valid.id);

        let conn = Connection::open(&db_path).expect("verify conn");
        let (status, err_msg): (String, Option<String>) = conn
            .query_row(
                "SELECT status, error_message FROM bridge_inbox WHERE id = 'poison-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("poison row exists");
        assert_eq!(status, "failed");
        assert!(err_msg.is_some());
    }
}
