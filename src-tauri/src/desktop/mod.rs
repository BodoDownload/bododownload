pub(crate) mod browsers;
mod notifications;
#[cfg(target_os = "macos")]
mod tray;

use std::sync::atomic::{AtomicBool, Ordering};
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

/// The small window a browser download opens in, so the main window stays where it is.
pub(crate) const OFFER_WINDOW: &str = "offer";

/// Opens (or brings forward) the small window that asks about a browser download.
///
/// Always called through [`open_offer_window_soon`], on the running event loop: a window built
/// there is registered at once, so the next offer finds it instead of building a second one.
/// Building it inside the single-instance callback (Windows' cross-process message) left it blank.
fn open_offer_window(app: &AppHandle) {
    // On Windows, building a webview pumps messages while WebView2 starts, so the next offer's
    // launch can arrive in the middle of this build, on this same thread. Building a second
    // window then broke both. The window being built shows every queued offer once it loads.
    static BUILDING: AtomicBool = AtomicBool::new(false);
    if BUILDING.load(Ordering::Acquire) {
        return;
    }
    if let Some(window) = app.get_webview_window(OFFER_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = tauri::WebviewWindowBuilder::new(
        app,
        OFFER_WINDOW,
        tauri::WebviewUrl::App("index.html#offer".into()),
    )
    .title("BodoDownload")
    .inner_size(420.0, 330.0)
    .resizable(true)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .center()
    .focused(true);
    BUILDING.store(true, Ordering::Release);
    let built = built.build();
    BUILDING.store(false, Ordering::Release);
    if let Err(error) = built {
        eprintln!("Could not open the download window: {error}");
        open_main_window(app);
    }
}

/// Opens the offer window on the main thread once the current callback has returned.
pub(crate) fn open_offer_window_soon(app: &AppHandle) {
    let handle = app.clone();
    if app.run_on_main_thread(move || open_offer_window(&handle)).is_err() {
        eprintln!("Could not open the download window: the app is closing");
    }
}

/// The offer window is done. After a download starts, keep it visible in the taskbar; when
/// the app was opened only for this offer and the person kept it in the browser, quit.
#[tauri::command]
pub(crate) fn offer_window_done(app: AppHandle, accepted: bool) {
    if let Some(window) = app.get_webview_window(OFFER_WINDOW) {
        let _ = window.close();
    }
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    if main.is_visible().unwrap_or(true) {
        return;
    }
    if accepted {
        let _ = main.show();
        let _ = main.minimize();
    } else if cfg!(not(target_os = "macos")) {
        app.exit(0);
    }
}

pub(crate) fn setup(app: &App) {
    // Started by the browser for one download: show only the download window.
    if std::env::args().any(|arg| arg == "--browser-offer") {
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.hide();
        }
        // Built once the event loop runs, like every other offer: a window built here is not
        // visible to `get_webview_window` until then, so a second offer arriving meanwhile
        // would try to build it again.
        open_offer_window_soon(app.handle());
    }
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
