#[path = "../../../../crates/slint-app/src/desktop/browsers.rs"]
pub(crate) mod browsers;
#[cfg(windows)]
pub(crate) mod native_queue;
mod notifications;
#[cfg(any(target_os = "macos", windows))]
mod tray;

use crate::incoming::desktop::Inbox;
use bododownload_engine::{DownloadState, Engine};
use tauri::{App, AppHandle, Builder, Emitter, Manager, Wry};

pub(crate) fn install(builder: Builder<Wry>) -> Builder<Wry> {
    let builder = builder
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| {
            if window.label() == OFFER_WINDOW
                && matches!(event, tauri::WindowEvent::CloseRequested { .. })
            {
                let app = window.app_handle();
                let claimed = app.state::<Inbox>().close_window();
                finish_offers(app, claimed);
            }
        });
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_clipboard_manager::init());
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
    let built = built.build();
    if let Err(error) = built {
        eprintln!("Could not open the download window: {error}");
        // Nobody can answer these offers now. The browser continues with its own downloads.
        app.state::<Inbox>().decline_all(false);
        #[cfg(windows)]
        if native_queue::finish_offers(app) {
            return;
        }
        open_main_window(app);
    }
}

/// Another launch of the app forwarded its arguments: a browser download, or the person
/// opening the app again. Asked from another thread, `run_on_main_thread` queues the work on the
/// event loop, which holds it until the current work (such as building a window) has returned;
/// asked on the main thread, it would run at once, inside that work.
pub(crate) fn second_launch_later(app: &AppHandle, args: Vec<String>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let handle = app.clone();
        if app
            .run_on_main_thread(move || second_launch(&handle, &args))
            .is_err()
        {
            eprintln!("Could not take a download from the browser: the app is closing");
        }
    });
}

fn second_launch(app: &AppHandle, args: &[String]) {
    if args.iter().any(|arg| arg == "--browser-offer") {
        if app.state::<Inbox>().idle(false) {
            return;
        }
        open_offer_window(app);
    } else {
        #[cfg(windows)]
        if args.iter().any(|arg| arg == "--full-app") && native_queue::show(app, true) {
            return;
        }
        open_main_window(app);
    }
    let _ = app.emit("browser-download-offer", ());
}

/// The offer window is done. After a download starts, keep it visible in the taskbar; when
/// the app was opened only for this offer and the person kept it in the browser, quit.
#[tauri::command]
pub(crate) fn offer_window_done(app: AppHandle, accepted: bool) {
    if !app.state::<Inbox>().idle(false) {
        let _ = app.emit("browser-download-offer", ());
        return;
    }
    if let Some(window) = app.get_webview_window(OFFER_WINDOW) {
        // Only a user-initiated close should cancel offers.
        let _ = window.destroy();
    }
    finish_offers(&app, accepted);
}

fn finish_offers(app: &AppHandle, accepted: bool) {
    #[cfg(windows)]
    if native_queue::finish_offers(app) {
        return;
    }
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    if main.is_visible().unwrap_or(true) {
        return;
    }
    if accepted || has_queue_work(app) {
        let _ = main.show();
        let _ = main.minimize();
    } else if cfg!(not(target_os = "macos")) && app.state::<Inbox>().idle(true) {
        app.exit(0);
    }
}

fn has_queue_work(app: &AppHandle) -> bool {
    let engine = app.state::<Engine>();
    // Held downloads do not count as active work but still belong in the taskbar.
    engine.has_transfer_work()
        || engine.has_running_transfers()
        || (engine.settings().queue_held
            && engine
                .list()
                .iter()
                .any(|job| job.state == DownloadState::Queued))
}

pub(crate) fn setup(app: &App) -> tauri::Result<()> {
    let offer_only = std::env::args().any(|arg| arg == "--browser-offer");
    #[cfg(windows)]
    native_queue::setup(app.handle(), offer_only)?;
    // Both queue implementations start hidden when Chrome opens only an offer.
    if offer_only {
        open_offer_window(app.handle());
    } else {
        open_main_window(app.handle());
    }
    #[cfg(not(feature = "mac-app-store"))]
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
    #[cfg(any(target_os = "macos", windows))]
    if native_feature_enabled("BODODOWNLOAD_DEV_TRAY") {
        match tray::setup(app.handle()) {
            // With a tray icon to come back to, closing the Windows queue hides it and
            // downloads keep going; Quit in the tray menu ends the app.
            #[cfg(windows)]
            Ok(()) => bododownload_native::keep_in_tray(true),
            #[cfg(not(windows))]
            Ok(()) => {}
            Err(error) => eprintln!("Could not set up the tray icon: {error}"),
        }
    }
    Ok(())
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
    #[cfg(windows)]
    if native_queue::show(app, false) {
        return;
    }
    #[cfg(target_os = "macos")]
    let _ = app.show();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserSetup {
    #[serde(flatten)]
    connector: browsers::Connector,
    folder: Option<std::path::PathBuf>,
    store: bool,
}

fn extension_folder(app: &AppHandle) -> Option<std::path::PathBuf> {
    let folder = app
        .path()
        .resource_dir()
        .ok()?
        .join("BodoDownload Extension");
    folder.join("manifest.json").is_file().then_some(folder)
}

// Trust only the published listing whose ID our native messaging host accepts.
fn extension_store(value: &str) -> Option<&str> {
    let path = value.strip_prefix("https://chromewebstore.google.com/detail/")?;
    let id = path.trim_end_matches('/').rsplit('/').next()?;
    if !path.contains(['?', '#', '\\'])
        && format!("chrome-extension://{id}/") == crate::browser_host::STORE_ORIGIN
    {
        Some(value)
    } else {
        None
    }
}

fn configured_store() -> Option<&'static str> {
    option_env!("BODODOWNLOAD_CHROME_STORE_URL").and_then(extension_store)
}

/// Refresh registration for browsers installed since the app started.
#[tauri::command]
pub(crate) async fn browser_connector(app: AppHandle) -> Result<Option<BrowserSetup>, String> {
    if cfg!(feature = "mac-app-store") {
        return Ok(None);
    }
    let connector = tauri::async_runtime::spawn_blocking(browsers::register)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not connect to browsers: {error}"))?;
    Ok(Some(BrowserSetup {
        connector,
        folder: extension_folder(&app),
        store: configured_store().is_some(),
    }))
}

#[tauri::command]
pub(crate) fn open_browser_extension_page(app: AppHandle, folder: bool) -> Result<(), String> {
    if cfg!(feature = "mac-app-store") {
        return Err("Browser integration is unavailable in this edition.".into());
    }
    if folder {
        let path = extension_folder(&app).ok_or("The browser extension folder is missing.")?;
        return tauri_plugin_opener::reveal_item_in_dir(path)
            .map_err(|error| format!("Could not show the extension folder: {error}"));
    }
    let page = configured_store().unwrap_or("https://bododownload.com/#browser-extension");
    tauri_plugin_opener::open_url(page, None::<&str>)
        .map_err(|error| format!("Could not open the extension page: {error}"))
}

#[cfg(test)]
mod extension_tests {
    use super::extension_store;

    #[test]
    fn accepts_only_our_chrome_web_store_listing() {
        let published = "https://chromewebstore.google.com/detail/bododownload/kkeibjlcjfamjfmbkabdkfihmlebfkjc";
        assert_eq!(extension_store(published), Some(published));
        assert_eq!(extension_store(""), None);
        assert_eq!(
            extension_store("https://chromewebstore.google.com/detail/bododownload/gjjjikammdocmkfdbahglcnoidlbfbbb"),
            None
        );
        assert_eq!(
            extension_store("https://chromewebstore.google.com/detail/bododownload/other"),
            None
        );
        assert_eq!(
            extension_store(&published.replace("google.com", "example.org")),
            None
        );
        assert_eq!(extension_store(&published.replace("https:", "http:")), None);
    }
}
