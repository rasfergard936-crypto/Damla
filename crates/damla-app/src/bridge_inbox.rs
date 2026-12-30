#![forbid(unsafe_code)]

use std::sync::Arc;

use damla_shared::{BRIDGE_WAKEUP_ARG, Database, DbError, sanitize_log_text};
use tokio::sync::Mutex;

use crate::engine::DownloadOrchestrator;
use crate::logging::AppLogger;
use crate::tools::ToolManager;

/// Komut satırı argüman listesinde `--bridge-wakeup` bayrağının bulunup bulunmadığını kontrol eder.
pub fn has_bridge_wakeup_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|arg| arg.as_ref() == BRIDGE_WAKEUP_ARG)
}

/// `bridge_inbox` tüketim çalıştırmasının özet sonucu.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BridgeDrainReport {
    pub enqueued_job_ids: Vec<String>,
    pub failed_inbox_ids: Vec<String>,
}

/// SQLite `bridge_inbox` tablosuna `damla-bridge` tarafından bırakılan tarayıcı isteklerini
/// atomik olarak devralıp `DownloadOrchestrator` kuyruğuna bağlayan tüketici.
#[derive(Clone)]
pub struct BridgeInboxConsumer {
    db: Database,
    orchestrator: DownloadOrchestrator,
    logger: AppLogger,
    drain_lock: Arc<Mutex<()>>,
}

impl BridgeInboxConsumer {
    pub fn new(db: Database, orchestrator: DownloadOrchestrator, logger: AppLogger) -> Self {
        Self {
            db,
            orchestrator,
            logger,
            drain_lock: Arc::new(Mutex::new(())),
        }
    }

    /// 4 harici araç diskte hazırsa `bridge_inbox` öğelerini işler; henüz hazır değilse
    /// öğeleri `pending` durumunda koruyarak ilk kurulum tamamlanınca işlenmesini sağlar.
    pub async fn drain_if_tools_ready(
        &self,
        tools: &ToolManager,
    ) -> Result<BridgeDrainReport, DbError> {
        if !tools.all_tools_present().await {
            return Ok(BridgeDrainReport::default());
        }
        self.drain_pending().await
    }

    /// Bekleyen (`pending`) tüm `bridge_inbox` öğelerini atomik olarak sahiplenir
    /// (`pending` → `processing`), tüm bağlamıyla (`url`, `headers`, `blob:`/`inline_manifest`,
    /// `page_url`, `base_url`) `DownloadOrchestrator::enqueue`'ya iletir ve sonucu kaydeder.
    pub async fn drain_pending(&self) -> Result<BridgeDrainReport, DbError> {
        let _guard = self.drain_lock.lock().await;
        let mut report = BridgeDrainReport::default();

        loop {
            let claimed = self.db.claim_pending_bridge_inbox_items().await?;
            if claimed.is_empty() {
                break;
            }

            for item in claimed {
                let inbox_id = item.id.clone();
                let request = item.into_enqueue_request();

                match self.orchestrator.enqueue(request).await {
                    Ok(job) => {
                        self.db
                            .mark_bridge_inbox_processed(inbox_id.clone(), job.id.clone())
                            .await?;
                        self.logger
                            .info(
                                Some(&job.id),
                                format!("köprü isteği kuyruğa eklendi (inbox={inbox_id})"),
                            )
                            .await;
                        report.enqueued_job_ids.push(job.id);
                    }
                    Err(err) => {
                        let safe_err = sanitize_log_text(&err.to_string());
                        self.logger
                            .warn(
                                None,
                                format!(
                                    "köprü isteği kuyruğa alınamadı (inbox={inbox_id}): {safe_err}"
                                ),
                            )
                            .await;
                        let _ = self
                            .db
                            .mark_bridge_inbox_failed(inbox_id.clone(), safe_err)
                            .await;
                        report.failed_inbox_ids.push(inbox_id);
                    }
                }
            }
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakeup_arg_detection_matches_exact_flag() {
        assert!(has_bridge_wakeup_arg(["damla-app", "--bridge-wakeup"]));
        assert!(has_bridge_wakeup_arg(["--bridge-wakeup"]));
        assert!(!has_bridge_wakeup_arg(["damla-app"]));
        assert!(!has_bridge_wakeup_arg(["damla-app", "--bridge-wakeup=1"]));
        assert!(!has_bridge_wakeup_arg(["damla-app", "--other"]));
    }
}
