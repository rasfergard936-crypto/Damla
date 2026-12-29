#![deny(unsafe_code)]

pub mod db;
pub mod engine;
pub mod logging;
pub mod paths;
pub mod platform_process;
pub mod tools;

use std::sync::Arc;

use tauri::Manager;

use crate::db::Database;
use crate::engine::DownloadOrchestrator;
use crate::logging::AppLogger;
use crate::paths::AppPaths;
use crate::platform_process::ProcessRegistry;
use crate::tools::ToolManager;

/// Faz A1–A2 çekirdek uygulama durumu.
pub struct AppState {
    pub paths: AppPaths,
    pub db: Database,
    pub processes: ProcessRegistry,
    pub tools: ToolManager,
    pub logger: AppLogger,
    pub orchestrator: DownloadOrchestrator,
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
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let paths =
                AppPaths::resolve().map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            paths
                .ensure_dirs()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;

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

            let app_handle = app.handle().clone();
            let signal_registry = processes_for_setup.clone();
            tauri::async_runtime::spawn(async move {
                signal_registry
                    .wait_and_terminate_on_signal(move || {
                        app_handle.exit(0);
                    })
                    .await;
            });

            app.manage(Arc::new(AppState {
                paths,
                db,
                processes: processes_for_setup,
                tools,
                logger,
                orchestrator,
            }));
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

    app.run(move |_app_handle, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            processes_for_events.terminate_all_blocking();
        }
    });
}
