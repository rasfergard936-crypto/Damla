#![forbid(unsafe_code)]

use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::engine::DownloadOrchestrator;
use crate::platform_process::ProcessRegistry;

const TRAY_ID: &str = "damla-tray";
const MENU_SHOW_ID: &str = "tray_show";
const MENU_QUIT_ID: &str = "tray_quit";

/// Ana pencereyi görünür kılar, simge durumundan çıkarır ve odaklar.
/// Hem `single-instance` geri çağrısı hem sistem tepsisi tarafından paylaşılır.
pub fn focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Sistem tepsisi ikonunu ve sade Türkçe bağlam menüsünü oluşturur.
pub fn setup_tray(
    app: &AppHandle,
    orchestrator: DownloadOrchestrator,
    processes: ProcessRegistry,
) -> Result<(), tauri::Error> {
    let show_item = MenuItemBuilder::with_id(MENU_SHOW_ID, "Damla'yı Göster").build(app)?;
    let quit_item = MenuItemBuilder::with_id(MENU_QUIT_ID, "Çıkış").build(app)?;

    let menu = MenuBuilder::new(app)
        .item(&show_item)
        .separator()
        .item(&quit_item)
        .build()?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("Damla")
        .show_menu_on_left_click(false)
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            MENU_SHOW_ID => focus_main_window(app_handle),
            MENU_QUIT_ID => {
                orchestrator.begin_shutdown();
                processes.terminate_all_blocking();
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                focus_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}
