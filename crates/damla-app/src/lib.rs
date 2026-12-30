#![deny(unsafe_code)]

pub mod bootstrap;
pub mod bridge_inbox;
pub mod bridge_setup;
pub mod db;
pub mod engine;
pub mod ipc;
pub mod licenses;
pub mod logging;
pub mod paths;
pub mod platform_process;
pub mod tools;
pub mod tray;

use std::sync::Arc;

use tauri::Manager;

use crate::bootstrap::BootstrapManager;
use crate::bridge_inbox::BridgeInboxConsumer;
use crate::db::Database;
use crate::engine::DownloadOrchestrator;
use crate::logging::AppLogger;
use crate::paths::AppPaths;
use crate::platform_process::ProcessRegistry;
use crate::tools::ToolManager;

/// Faz A1–B1 çekirdek uygulama durumu.
pub struct AppState {
    pub paths: AppPaths,
    pub db: Database,
    pub processes: ProcessRegistry,
    pub tools: ToolManager,
    pub logger: AppLogger,
    pub orchestrator: DownloadOrchestrator,
    pub bootstrap: BootstrapManager,
    pub bridge_inbox: BridgeInboxConsumer,
}

#[forbid(unsafe_code)]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let processes = ProcessRegistry::new();
    let processes_for_setup = processes.clone();
    let processes_for_events = processes.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            tray::focus_main_window(app);
            if bridge_inbox::has_bridge_wakeup_arg(&args)
                && let Some(state) = app.try_state::<Arc<AppState>>()
            {
                let consumer = state.bridge_inbox.clone();
                let tools = state.tools.clone();
                let logger = state.logger.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = consumer.drain_if_tools_ready(&tools).await {
                        logger
                            .error(None, format!("köprü kutusu işlenemedi: {err}"))
                            .await;
                    }
                });
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            ipc::get_bootstrap_status,
            ipc::ensure_tools_ready,
            ipc::check_tool_updates,
            ipc::list_downloads,
            ipc::enqueue_download,
            ipc::pause_download,
            ipc::resume_download,
            ipc::cancel_download,
            ipc::retry_download,
            ipc::remove_download,
            ipc::open_downloaded_file,
            ipc::reveal_downloaded_file,
            ipc::get_settings,
            ipc::save_settings,
            ipc::get_open_source_licenses,
            ipc::get_browser_extension_status,
            ipc::register_browser_extension,
        ])
        .setup(move |app| {
            let paths =
                AppPaths::resolve().map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            paths
                .ensure_dirs()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            bridge_setup::persist_app_launcher_path(&paths);

            let db_path = paths.db_path.clone();
            let (db, recovered) =
                tauri::async_runtime::block_on(Database::open_and_recover(db_path))
                    .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            if recovered > 0 {
                tracing::info!(
                    "Başlangıç kurtarması: {recovered} yarım kalan indirme duraklatıldı"
                );
            }

            let tools = ToolManager::new(paths.clone(), processes_for_setup.clone())
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            let logger = AppLogger::new(paths.log_path.clone());
            let orchestrator = DownloadOrchestrator::new(
                db.clone(),
                paths.clone(),
                processes_for_setup.clone(),
                &tools,
                logger.clone(),
            );

            let initial_ready = tauri::async_runtime::block_on(tools.all_tools_present());
            let bootstrap = BootstrapManager::new(initial_ready);
            let bridge_inbox =
                BridgeInboxConsumer::new(db.clone(), orchestrator.clone(), logger.clone());
            if initial_ready {
                bootstrap.spawn_daily_update_once(tools.clone(), db.clone(), logger.clone());
            }

            let startup_paths = paths.clone();
            let startup_consumer = bridge_inbox.clone();
            let startup_orchestrator = orchestrator.clone();
            let startup_logger = logger.clone();
            let bridge_autoreg_logger = logger.clone();
            let poll_db = db.clone();
            let poll_consumer = bridge_inbox.clone();
            let poll_tools = tools.clone();
            let poll_logger = logger.clone();
            let tray_orchestrator = orchestrator.clone();
            let tray_processes = processes_for_setup.clone();
            let signal_registry = processes_for_setup.clone();
            let signal_orchestrator = orchestrator.clone();

            // Her açılışta kurulu tüm tarayıcılara köprüyü kod istemeden otomatik bağla.
            tauri::async_runtime::spawn(async move {
                match tokio::task::spawn_blocking(move || {
                    bridge_setup::ensure_browser_extension_registered(&startup_paths)
                })
                .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => {
                        bridge_autoreg_logger
                            .warn(
                                None,
                                format!("otomatik tarayıcı köprü kaydı atlandı: {err}"),
                            )
                            .await;
                    }
                    Err(err) => {
                        bridge_autoreg_logger
                            .warn(
                                None,
                                format!("otomatik tarayıcı köprü görevi hatası: {err}"),
                            )
                            .await;
                    }
                }
            });

            app.manage(Arc::new(AppState {
                paths,
                db,
                processes: processes_for_setup,
                tools,
                logger,
                orchestrator: orchestrator.clone(),
                bootstrap,
                bridge_inbox,
            }));

            ipc::spawn_orchestrator_event_bridge(app.handle().clone(), orchestrator);

            if bridge_inbox::has_bridge_wakeup_arg(std::env::args()) {
                tray::focus_main_window(app.handle());
            }
            if initial_ready {
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = startup_consumer.drain_pending().await {
                        startup_logger
                            .error(None, format!("başlangıç köprü kutusu işlenemedi: {err}"))
                            .await;
                    }
                    // Yeniden başlatma öncesi `Sırada` (`Queued`) kalmış işleri başlat.
                    startup_orchestrator.pump_queue().await;
                });
            }

            // DBus / single-instance sinyali kaçırılsa bile `bridge_inbox`'ta bekleyen tarayıcı
            // isteklerini düşük maliyetli hafif kontrolle (~1.5s) yakalayan güvenlik ağı.
            let poll_app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_millis(1500));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    let pending = match poll_db.count_pending_bridge_inbox_items().await {
                        Ok(count) => count,
                        Err(_) => continue,
                    };
                    if pending == 0 {
                        continue;
                    }
                    match poll_consumer.drain_if_tools_ready(&poll_tools).await {
                        Ok(report) if !report.enqueued_job_ids.is_empty() => {
                            tray::focus_main_window(&poll_app_handle);
                        }
                        Ok(_) => {}
                        Err(err) => {
                            poll_logger
                                .error(None, format!("köprü kutusu periyodik işlenemedi: {err}"))
                                .await;
                        }
                    }
                }
            });

            if let Err(err) = tray::setup_tray(app.handle(), tray_orchestrator, tray_processes) {
                tracing::warn!("Sistem tepsisi ikonu oluşturulamadı: {err}");
            }

            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if signal_registry.wait_for_shutdown_signal().await {
                    signal_orchestrator.begin_shutdown();
                    signal_registry.terminate_all_async().await;
                    signal_orchestrator
                        .shutdown_and_pause_all(std::time::Duration::from_millis(500))
                        .await;
                    app_handle.exit(0);
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!());

    let app = match app {
        Ok(app) => app,
        Err(err) => {
            tracing::error!("Damla masaüstü uygulaması başlatılamadı: {err}");
            eprintln!("Damla masaüstü uygulaması başlatılamadı: {err}");
            std::process::exit(1);
        }
    };

    app.run(move |app_handle, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                state.orchestrator.begin_shutdown();
            }
            processes_for_events.terminate_all_blocking();
        }
    });
}
