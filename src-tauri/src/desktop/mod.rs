pub(crate) mod browsers;
mod notifications;
#[cfg(target_os = "macos")]
mod tray;

use tauri::{App, AppHandle, Builder, Emitter, Manager, Wry};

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
fn open_offer_window(app: &AppHandle) {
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
    eprintln!("[launch] building the download window on {:?}", std::thread::current().id());
    let built = built.build();
    eprintln!("[launch] built the download window: {}", built.is_ok());
    if let Err(error) = built {
        eprintln!("Could not open the download window: {error}");
        open_main_window(app);
    }
}

/// Another launch of the app forwarded its arguments: a browser download, or the person
/// opening the app again. Asked from another thread, `run_on_main_thread` queues the work on the
/// event loop, which holds it until the current work (such as building a window) has returned;
/// asked on the main thread, it would run at once, inside that work.
pub(crate) fn second_launch_later(app: &AppHandle, args: Vec<String>) {
    eprintln!("[launch] second launch received on {:?}", std::thread::current().id());
    let app = app.clone();
    std::thread::spawn(move || {
        let handle = app.clone();
        if app.run_on_main_thread(move || second_launch(&handle, &args)).is_err() {
            eprintln!("Could not take a download from the browser: the app is closing");
        }
    });
}

fn second_launch(app: &AppHandle, args: &[String]) {
    eprintln!("[launch] handling second launch on {:?}", std::thread::current().id());
    if args.iter().any(|arg| arg == "--browser-offer") {
        open_offer_window(app);
    } else {
        open_main_window(app);
    }
    let _ = app.emit("browser-download-offer", ());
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
        open_offer_window(app.handle());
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
