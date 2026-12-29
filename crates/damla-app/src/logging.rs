#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use damla_shared::{sanitize_command_for_log, sanitize_log_text};

/// Teknik hata ve süreç çıktılarını gizli başlıkları maskeleyerek
/// `$XDG_DATA_HOME/damla/app.log` / `%LOCALAPPDATA%\Damla\app.log` dosyasına yazar.
#[derive(Debug, Clone)]
pub struct AppLogger {
    path: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

impl AppLogger {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn info(&self, job_id: Option<&str>, message: impl AsRef<str>) {
        self.write_entry("INFO", job_id, message.as_ref()).await;
    }

    pub async fn warn(&self, job_id: Option<&str>, message: impl AsRef<str>) {
        self.write_entry("WARN", job_id, message.as_ref()).await;
    }

    pub async fn error(&self, job_id: Option<&str>, message: impl AsRef<str>) {
        self.write_entry("ERROR", job_id, message.as_ref()).await;
    }

    pub async fn command(&self, job_id: &str, program: &Path, args: &[String]) {
        let masked = sanitize_command_for_log(&program.to_string_lossy(), args);
        self.write_sanitized_entry("CMD", Some(job_id), &masked)
            .await;
    }

    async fn write_entry(&self, level: &'static str, job_id: Option<&str>, raw_message: &str) {
        let sanitized = sanitize_log_text(raw_message);
        self.write_sanitized_entry(level, job_id, &sanitized).await;
    }

    async fn write_sanitized_entry(
        &self,
        level: &'static str,
        job_id: Option<&str>,
        sanitized: &str,
    ) {
        let timestamp = Utc::now().to_rfc3339();
        let line = match job_id {
            Some(id) => format!("[{timestamp}] [{level}] [job={id}] {sanitized}\n"),
            None => format!("[{timestamp}] [{level}] {sanitized}\n"),
        };

        let path = self.path.clone();
        let lock = Arc::clone(&self.write_lock);

        let _ = tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = file.write_all(line.as_bytes());
                let _ = file.flush();
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn logger_writes_sanitized_entries_to_app_log() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let log_path = tmp.path().join("app.log");
        let logger = AppLogger::new(log_path.clone());

        logger
            .command(
                "job-42",
                Path::new("/bin/N_m3u8DL-RE"),
                &[
                    "https://cdn.example.com/master.m3u8".to_owned(),
                    "-H".to_owned(),
                    "Cookie: secret_session=xyz987".to_owned(),
                    "-H".to_owned(),
                    "Referer: https://example.com".to_owned(),
                ],
            )
            .await;
        logger
            .error(
                Some("job-42"),
                "stderr line\nAuthorization: Bearer top-secret-token",
            )
            .await;

        let content = std::fs::read_to_string(&log_path).expect("app.log okunmalı");
        assert!(content.contains("[CMD] [job=job-42]"));
        assert!(content.contains("Cookie: [MASKED]"));
        assert!(content.contains("Referer: https://example.com"));
        assert!(content.contains("Authorization: [MASKED]"));
        assert!(!content.contains("xyz987"));
        assert!(!content.contains("top-secret-token"));
    }
}
