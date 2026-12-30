#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::Arc;

use damla_shared::{
    AppSettings, DownloadJob, DownloadStatus, EnqueueRequest, MediaFormat, UserErrorCode,
    VideoQuality, user_friendly_message,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::broadcast;

use crate::AppState;
use crate::bootstrap::{BootstrapStatusEvent, classify_tool_error};
use crate::bridge_setup::{
    BrowserExtensionStatus, inspect_browser_extension_status,
    register_browser_extension as register_browser_extension_impl,
};
use crate::engine::{DownloadOrchestrator, OrchestratorError, OrchestratorEvent};
use crate::licenses::{OpenSourceLicense, open_source_licenses};

pub const EVENT_BOOTSTRAP_STATUS: &str = "bootstrap-status";
pub const EVENT_DOWNLOAD_PROGRESS: &str = "download-progress";
pub const EVENT_DOWNLOAD_STATUS: &str = "download-status";
pub const EVENT_DOWNLOADS_REFRESH: &str = "downloads-refresh";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUpdateReport {
    pub updated_count: usize,
    pub message: String,
}

/// Orkestratörün yayınladığı olayları Tauri frontend'ine (`download-progress`, `download-status`)
/// ve masaüstü bildirimlerine köprüler.
pub fn spawn_orchestrator_event_bridge(app_handle: AppHandle, orchestrator: DownloadOrchestrator) {
    let mut rx = orchestrator.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(OrchestratorEvent::Progress(update)) => {
                    let _ = app_handle.emit(EVENT_DOWNLOAD_PROGRESS, update);
                }
                Ok(OrchestratorEvent::JobUpdated(job)) => {
                    let _ = app_handle.emit(EVENT_DOWNLOAD_STATUS, job);
                }
                Ok(OrchestratorEvent::JobCompleted(job)) => {
                    maybe_notify_completed(&app_handle, &job);
                }
                Ok(OrchestratorEvent::JobFailed { .. }) => {
                    // `JobUpdated` hemen ardından yayınlanır; çift olay önlenir.
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let _ = app_handle.emit(EVENT_DOWNLOADS_REFRESH, ());
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn maybe_notify_completed(app: &AppHandle, job: &DownloadJob) {
    let is_focused = app
        .get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false);
    if is_focused {
        return;
    }

    let title = job
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("İndirme");
    let body = format!("{title} tamamlandı.");

    let _ = app
        .notification()
        .builder()
        .title("Damla")
        .body(body)
        .show();
}

#[tauri::command]
pub async fn get_bootstrap_status(
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatusEvent, String> {
    let current = state.bootstrap.snapshot();
    if current.phase == crate::bootstrap::BootstrapPhase::Ready {
        return Ok(current);
    }
    if !state.bootstrap.is_in_flight() && state.tools.all_tools_present().await {
        return Ok(BootstrapStatusEvent::ready());
    }
    Ok(current)
}

#[tauri::command]
pub async fn ensure_tools_ready(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatusEvent, String> {
    let app_for_emit = app.clone();
    let status = state
        .bootstrap
        .ensure_ready(&state.tools, &state.db, &state.logger, move |ev| {
            let _ = app_for_emit.emit(EVENT_BOOTSTRAP_STATUS, ev);
        })
        .await;
    if status.phase == crate::bootstrap::BootstrapPhase::Ready {
        let consumer = state.bridge_inbox.clone();
        let orchestrator = state.orchestrator.clone();
        let logger = state.logger.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = consumer.drain_pending().await {
                logger
                    .error(
                        None,
                        format!("kurulum sonrası köprü kutusu işlenemedi: {err}"),
                    )
                    .await;
            }
            orchestrator.pump_queue().await;
        });
    }
    Ok(status)
}

#[tauri::command]
pub async fn check_tool_updates(
    state: State<'_, Arc<AppState>>,
) -> Result<ToolUpdateReport, String> {
    match state.tools.check_and_update_all(&state.db).await {
        Ok(updated_count) => {
            let message = if updated_count > 0 {
                "Bileşenler güncellendi.".to_owned()
            } else {
                "Tüm bileşenler güncel.".to_owned()
            };
            Ok(ToolUpdateReport {
                updated_count,
                message,
            })
        }
        Err(err) => {
            state
                .logger
                .error(None, format!("araç güncelleme denetimi başarısız: {err}"))
                .await;
            let code = classify_tool_error(&err);
            Err(user_friendly_message(code).to_owned())
        }
    }
}

#[tauri::command]
pub async fn list_downloads(state: State<'_, Arc<AppState>>) -> Result<Vec<DownloadJob>, String> {
    state
        .orchestrator
        .list_jobs()
        .await
        .map_err(|err| map_orchestrator_error(&state, None, err))
}

#[tauri::command]
pub async fn enqueue_download(
    state: State<'_, Arc<AppState>>,
    url: String,
    format: MediaFormat,
    quality: VideoQuality,
) -> Result<DownloadJob, String> {
    if !state.tools.all_tools_present().await {
        return Err("Damla ilk kullanım için hazırlanıyor. Lütfen kısa süre bekleyin.".to_owned());
    }

    let request = EnqueueRequest::simple(url, format, quality);
    state
        .orchestrator
        .enqueue(request)
        .await
        .map_err(|err| map_orchestrator_error(&state, None, err))
}

#[tauri::command]
pub async fn pause_download(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<DownloadJob, String> {
    state
        .orchestrator
        .pause_job(&job_id)
        .await
        .map_err(|err| map_orchestrator_error(&state, Some(&job_id), err))
}

#[tauri::command]
pub async fn resume_download(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<DownloadJob, String> {
    if !state.tools.all_tools_present().await {
        return Err("Damla ilk kullanım için hazırlanıyor. Lütfen kısa süre bekleyin.".to_owned());
    }

    state
        .orchestrator
        .resume_job(&job_id)
        .await
        .map_err(|err| map_orchestrator_error(&state, Some(&job_id), err))
}

#[tauri::command]
pub async fn cancel_download(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<DownloadJob, String> {
    state
        .orchestrator
        .cancel_job(&job_id)
        .await
        .map_err(|err| map_orchestrator_error(&state, Some(&job_id), err))
}

#[tauri::command]
pub async fn retry_download(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<DownloadJob, String> {
    if !state.tools.all_tools_present().await {
        return Err("Damla ilk kullanım için hazırlanıyor. Lütfen kısa süre bekleyin.".to_owned());
    }

    state
        .orchestrator
        .retry_job(&job_id)
        .await
        .map_err(|err| map_orchestrator_error(&state, Some(&job_id), err))
}

#[tauri::command]
pub async fn remove_download(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<bool, String> {
    state
        .orchestrator
        .remove_job(&job_id)
        .await
        .map_err(|err| map_orchestrator_error(&state, Some(&job_id), err))
}

#[tauri::command]
pub async fn open_downloaded_file(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<(), String> {
    let output_path = resolve_completed_output_path(&state, &job_id).await?;
    if !tokio::fs::try_exists(Path::new(&output_path))
        .await
        .unwrap_or(false)
    {
        return Err("Dosya bulunamadı. Taşınmış veya silinmiş olabilir.".to_owned());
    }

    let app_for_open = app.clone();
    let path_for_open = output_path.clone();
    let open_res = tokio::task::spawn_blocking(move || {
        app_for_open
            .opener()
            .open_path(&path_for_open, None::<&str>)
    })
    .await;

    match open_res {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => {
            state
                .logger
                .error(Some(&job_id), format!("dosya açılamadı: {err}"))
                .await;
            Err("Dosya varsayılan oynatıcı ile açılamadı.".to_owned())
        }
        Err(join_err) => {
            state
                .logger
                .error(
                    Some(&job_id),
                    format!("dosya açma görevi başarısız: {join_err}"),
                )
                .await;
            Err("Dosya varsayılan oynatıcı ile açılamadı.".to_owned())
        }
    }
}

#[tauri::command]
pub async fn reveal_downloaded_file(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<(), String> {
    let output_path = resolve_completed_output_path(&state, &job_id).await?;
    let target = Path::new(&output_path);

    if tokio::fs::try_exists(target).await.unwrap_or(false) {
        let app_for_reveal = app.clone();
        let target_owned = target.to_path_buf();
        let reveal_res = tokio::task::spawn_blocking(move || {
            app_for_reveal.opener().reveal_item_in_dir(&target_owned)
        })
        .await;
        match reveal_res {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(err)) => {
                state
                    .logger
                    .warn(
                        Some(&job_id),
                        format!("klasörde gösterilemedi, üst klasör açılacak: {err}"),
                    )
                    .await;
            }
            Err(join_err) => {
                state
                    .logger
                    .warn(
                        Some(&job_id),
                        format!(
                            "klasörde gösterme görevi başarısız, üst klasör açılacak: {join_err}"
                        ),
                    )
                    .await;
            }
        }
    }

    if let Some(parent) = target.parent()
        && tokio::fs::try_exists(parent).await.unwrap_or(false)
    {
        let app_for_open = app.clone();
        let parent_str = parent.to_string_lossy().into_owned();
        let open_res = tokio::task::spawn_blocking(move || {
            app_for_open.opener().open_path(&parent_str, None::<&str>)
        })
        .await;
        return match open_res {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err("Dosya klasörü açılamadı.".to_owned()),
        };
    }

    Err("Dosya bulunamadı. Taşınmış veya silinmiş olabilir.".to_owned())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> Result<AppSettings, String> {
    let default_dir = state
        .paths
        .default_download_dir
        .to_string_lossy()
        .into_owned();
    state.db.load_settings(default_dir).await.map_err(|err| {
        let logger = state.logger.clone();
        tokio::spawn(async move {
            logger
                .error(None, format!("ayarlar okunamadı: {err}"))
                .await;
        });
        "Ayarlar yüklenemedi.".to_owned()
    })
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, Arc<AppState>>,
    mut settings: AppSettings,
) -> Result<AppSettings, String> {
    let trimmed_dir = settings.download_dir.trim();
    if trimmed_dir.is_empty() {
        settings.download_dir = state
            .paths
            .default_download_dir
            .to_string_lossy()
            .into_owned();
    } else {
        settings.download_dir = trimmed_dir.to_owned();
    }

    if let Err(err) = tokio::fs::create_dir_all(&settings.download_dir).await {
        state
            .logger
            .error(
                None,
                format!(
                    "indirme klasörü doğrulanamadı ({}): {err}",
                    settings.download_dir
                ),
            )
            .await;
        return Err(user_friendly_message(UserErrorCode::PermissionDenied).to_owned());
    }

    state
        .db
        .save_settings(settings.clone())
        .await
        .map_err(|err| {
            let logger = state.logger.clone();
            tokio::spawn(async move {
                logger
                    .error(None, format!("ayarlar kaydedilemedi: {err}"))
                    .await;
            });
            "Ayarlar kaydedilemedi.".to_owned()
        })?;

    Ok(settings)
}

#[tauri::command]
pub fn get_open_source_licenses() -> Vec<OpenSourceLicense> {
    open_source_licenses()
}

#[tauri::command]
pub async fn get_browser_extension_status(
    state: State<'_, Arc<AppState>>,
) -> Result<BrowserExtensionStatus, String> {
    let paths = state.paths.clone();
    tokio::task::spawn_blocking(move || inspect_browser_extension_status(&paths))
        .await
        .map_err(|_| "Tarayıcı bağlantısı denetlenemedi.".to_owned())
}

#[tauri::command]
pub async fn register_browser_extension(
    state: State<'_, Arc<AppState>>,
    extension_id: Option<String>,
) -> Result<BrowserExtensionStatus, String> {
    let paths = state.paths.clone();
    let logger = state.logger.clone();
    let result = tokio::task::spawn_blocking(move || {
        register_browser_extension_impl(&paths, extension_id.as_deref())
    })
    .await
    .map_err(|_| "Tarayıcı bağlantısı kaydedilemedi.".to_owned())?;

    if let Err(ref err) = result {
        logger
            .warn(
                None,
                format!("tarayıcı eklentisi kaydı tamamlanamadı: {err}"),
            )
            .await;
    }

    result
}

async fn resolve_completed_output_path(
    state: &Arc<AppState>,
    job_id: &str,
) -> Result<String, String> {
    let job = state
        .orchestrator
        .get_job(job_id)
        .await
        .map_err(|err| map_orchestrator_error(state, Some(job_id), err))?
        .ok_or_else(|| "İndirme kaydı bulunamadı.".to_owned())?;

    if job.status != DownloadStatus::Completed {
        return Err("İndirme henüz tamamlanmadı.".to_owned());
    }

    job.output_path
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| "Dosya yolu bulunamadı.".to_owned())
}

fn map_orchestrator_error(
    state: &Arc<AppState>,
    job_id: Option<&str>,
    err: OrchestratorError,
) -> String {
    match err {
        OrchestratorError::UserMessage(msg) => msg.to_owned(),
        OrchestratorError::JobNotFound(_) => "İndirme kaydı bulunamadı.".to_owned(),
        OrchestratorError::InvalidState(_) => {
            "Bu işlem mevcut indirme durumunda uygulanamıyor.".to_owned()
        }
        other => {
            let logger = state.logger.clone();
            let id_owned = job_id.map(str::to_owned);
            let details = other.to_string();
            tokio::spawn(async move {
                logger.error(id_owned.as_deref(), details).await;
            });
            user_friendly_message(UserErrorCode::Unknown).to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use damla_shared::{SpeedLimit, SubtitleMode, ThemeMode};

    #[test]
    fn ipc_enum_json_wire_contract_matches_frontend() {
        assert_eq!(
            serde_json::to_string(&MediaFormat::VideoMp4).unwrap(),
            "\"video_mp4\""
        );
        assert_eq!(
            serde_json::to_string(&MediaFormat::AudioMp3).unwrap(),
            "\"audio_mp3\""
        );
        assert_eq!(
            serde_json::to_string(&VideoQuality::Best).unwrap(),
            "\"best\""
        );
        assert_eq!(
            serde_json::to_string(&VideoQuality::P1080).unwrap(),
            "\"p1080\""
        );
        assert_eq!(
            serde_json::to_string(&VideoQuality::P720).unwrap(),
            "\"p720\""
        );
        assert_eq!(
            serde_json::to_string(&VideoQuality::P480).unwrap(),
            "\"p480\""
        );
        assert_eq!(
            serde_json::to_string(&SpeedLimit::Unlimited).unwrap(),
            "\"unlimited\""
        );
        assert_eq!(
            serde_json::to_string(&SpeedLimit::Mbps2).unwrap(),
            "\"mbps2\""
        );
        assert_eq!(
            serde_json::to_string(&SpeedLimit::Mbps5).unwrap(),
            "\"mbps5\""
        );
        assert_eq!(
            serde_json::to_string(&SpeedLimit::Mbps10).unwrap(),
            "\"mbps10\""
        );
        assert_eq!(
            serde_json::to_string(&SubtitleMode::Off).unwrap(),
            "\"off\""
        );
        assert_eq!(
            serde_json::to_string(&SubtitleMode::AutoTrEn).unwrap(),
            "\"auto_tr_en\""
        );
        assert_eq!(
            serde_json::to_string(&ThemeMode::System).unwrap(),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&ThemeMode::Light).unwrap(),
            "\"light\""
        );
        assert_eq!(serde_json::to_string(&ThemeMode::Dark).unwrap(), "\"dark\"");
    }

    #[test]
    fn open_source_licenses_list_is_complete() {
        let list = get_open_source_licenses();
        assert!(list.len() >= 8);
        assert!(list.iter().all(|item| !item.name.is_empty()
            && !item.license.is_empty()
            && item.url.starts_with("https://")));
    }

    #[test]
    fn capabilities_default_enforces_least_privilege_and_clipboard_read() {
        let raw = include_str!("../capabilities/default.json");
        let parsed: serde_json::Value =
            serde_json::from_str(raw).expect("capabilities/default.json geçerli JSON olmalı");
        let perms = parsed["permissions"]
            .as_array()
            .expect("permissions dizisi bulunmalı");

        assert!(
            perms
                .iter()
                .any(|p| p.as_str() == Some("clipboard-manager:allow-read-text")),
            "clipboard-manager:allow-read-text yetkisi zorunludur"
        );
        assert!(
            perms
                .iter()
                .any(|p| p.as_str() == Some("dialog:allow-open")),
            "dialog:allow-open yetkisi bulunmalıdır"
        );

        // Kullanılmayan bildirim webview yetkileri veya geniş opener:default bulunmamalıdır.
        for p in perms {
            if let Some(s) = p.as_str() {
                assert!(
                    !s.starts_with("notification:"),
                    "Kullanılmayan bildirim webview yetkisi kaldırılmalı: {s}"
                );
                assert_ne!(
                    s, "opener:default",
                    "Geniş opener:default yerine yalnızca https://* kapsamlı opener:allow-open-url kullanılmalı"
                );
            }
        }

        let scoped_opener = perms.iter().find(|p| {
            p.as_object()
                .and_then(|o| o.get("identifier"))
                .and_then(|v| v.as_str())
                == Some("opener:allow-open-url")
        });
        let allow_list = scoped_opener
            .and_then(|o| o.get("allow"))
            .and_then(|v| v.as_array())
            .expect("opener:allow-open-url için allow kapsamı tanımlı olmalı");
        assert_eq!(allow_list.len(), 1);
        assert_eq!(allow_list[0]["url"].as_str(), Some("https://*"));
    }
}
