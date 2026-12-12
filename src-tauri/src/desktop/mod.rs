pub(crate) mod browsers;
mod notifications;
#[cfg(target_os = "macos")]
mod tray;

use tauri::{App, AppHandle, Builder, Manager, Wry};

pub(crate) fn install(builder: Builder<Wry>) -> Builder<Wry> {
    let builder = builder.plugin(tauri_plugin_notification::init());
    #[cfg(target_os = "macos")]
    let builder = builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .on_window_event(|window, event| {
            let tauri::WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            if window.label() == "main"
                && window.app_handle().tray_by_id(tray::ID).is_some()
                && window.hide().is_ok()
            {
                api.prevent_close();
            }
        });
    builder
}

pub(crate) fn setup(app: &App) {
    std::thread::spawn(|| {
        if let Err(error) = browsers::register() {
            eprintln!("Could not connect BodoDownload to browsers: {error}");
        }
    });
    if native_feature_enabled("BODODOWNLOAD_DEV_NOTIFICATIONS") {
        if let Err(error) = notifications::setup(app.handle()) {
            eprintln!("Could not set up desktop notifications: {error}");
        }
    }
    #[cfg(target_os = "macos")]
    if native_feature_enabled("BODODOWNLOAD_DEV_TRAY") {
        if let Err(error) = tray::setup(app.handle()) {
            eprintln!("Could not set up the menu bar: {error}");
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn run_event(app: &AppHandle, event: tauri::RunEvent) {
    if let tauri::RunEvent::Reopen {
        has_visible_windows: false,
        ..
    } = event
    {
        open_main_window(app);
    }
}

fn native_feature_enabled(debug_override: &str) -> bool {
    !cfg!(debug_assertions)
        || std::env::var_os("BODODOWNLOAD_DEV_DATA_DIR").is_none()
        || std::env::var_os(debug_override).as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn open_main_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.show();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Which browsers can hand downloads to the app. Registers again, so a browser installed
/// since the app started shows up.
#[tauri::command]
pub(crate) async fn browser_connector() -> Result<browsers::Connector, String> {
    tauri::async_runtime::spawn_blocking(browsers::register)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not connect to browsers: {error}"))
}

/// Where people get the browser extension until it is in the browsers' stores.
const EXTENSION_PAGE: &str = "https://github.com/BodoDownload/releases/releases/latest";

#[tauri::command]
pub(crate) fn open_browser_extension_page() -> Result<(), String> {
    tauri_plugin_opener::open_url(EXTENSION_PAGE, None::<&str>)
        .map_err(|error| format!("Could not open the extension page: {error}"))
}
