pub(crate) mod browsers;
mod notifications;
#[cfg(any(target_os = "macos", windows))]
mod tray;

use crate::incoming::desktop::Inbox;
use bododownload_engine::{DownloadState, Engine};
use std::sync::Mutex;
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
    #[cfg(any(target_os = "macos", windows))]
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
        app.state::<Inbox>().close_window();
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
        if app.run_on_main_thread(move || second_launch(&handle, &args)).is_err() {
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

// An earlier receipt may already have finished by the time the last offer
// closes. Remember the Rust acknowledgement even if Chrome's window exits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launch {
    OfferOnly,
    Accepted,
    Interactive,
}

#[derive(Debug, PartialEq, Eq)]
enum AfterOffer {
    KeepWindow,
    Minimize,
    ExitIfIdle,
}

impl Launch {
    fn accept(&mut self) {
        if *self == Self::OfferOnly {
            *self = Self::Accepted;
        }
    }

    fn finish(&mut self, work: bool) -> AfterOffer {
        match self {
            Self::Interactive => AfterOffer::KeepWindow,
            Self::OfferOnly if !work => AfterOffer::ExitIfIdle,
            _ => {
                *self = Self::Interactive;
                AfterOffer::Minimize
            }
        }
    }
}

pub(crate) fn accepted_offer(app: &AppHandle) {
    app.state::<Mutex<Launch>>()
        .lock()
        .expect("queue launch")
        .accept();
}

fn finish_offers(app: &AppHandle, accepted: bool) {
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    let work = accepted || has_queue_work(app);
    let action = app.state::<Mutex<Launch>>()
        .lock()
        .expect("queue launch")
        .finish(work);
    match action {
        // A hidden tray window is still an interactive session.
        AfterOffer::KeepWindow => {}
        AfterOffer::Minimize => {
            let _ = main.show();
            let _ = main.minimize();
        }
        AfterOffer::ExitIfIdle => {
            if cfg!(not(target_os = "macos")) && app.state::<Inbox>().idle(true) {
                app.exit(0);
            }
        }
    }
}

fn has_queue_work(app: &AppHandle) -> bool {
    let engine = app.state::<Engine>();
    // Held downloads do not count as active work but still belong in the taskbar.
    engine.has_transfer_work()
        || engine.has_running_transfers()
        || (engine.settings().queue_held
            && engine.list().iter().any(|job| job.state == DownloadState::Queued))
}

// Tauri centers the hidden window on the primary display by default. If a
// Windows launcher supplied a position, honor it before the first show.
#[cfg(windows)]
fn position_at_launch(app: &App) -> tauri::Result<()> {
    use windows_sys::Win32::System::Threading::{GetStartupInfoW, STARTF_USEPOSITION, STARTUPINFOW};

    let mut startup = STARTUPINFOW::default();
    // SAFETY: GetStartupInfoW writes into the provided STARTUPINFOW for this process.
    unsafe { GetStartupInfoW(&mut startup) };
    if startup.dwFlags & STARTF_USEPOSITION != 0 {
        let position = tauri::PhysicalPosition::new(startup.dwX as i32, startup.dwY as i32);
        if let Some(window) = app.get_webview_window("main") {
            if window.monitor_from_point(position.x.into(), position.y.into())?.is_some() {
                window.set_position(position)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn setup(app: &App) {
    #[cfg(windows)]
    if let Err(error) = position_at_launch(app) {
        eprintln!("Could not position the main window: {error}");
    }
    let offer_only = std::env::args().any(|arg| arg == "--browser-offer");
    app.manage(Mutex::new(if offer_only {
        Launch::OfferOnly
    } else {
        Launch::Interactive
    }));
    // The main window starts hidden so a browser launch shows only the offer.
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
        if let Err(error) = tray::setup(app.handle()) {
            eprintln!("Could not set up the tray icon: {error}");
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
    *app.state::<Mutex<Launch>>().lock().expect("queue launch") = Launch::Interactive;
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

#[cfg(test)]
mod launch_tests {
    use super::{AfterOffer, Launch};

    #[test]
    fn cold_decline_exits_only_without_existing_work() {
        let mut launch = Launch::OfferOnly;
        assert_eq!(launch.finish(false), AfterOffer::ExitIfIdle);
        assert_eq!(launch.finish(true), AfterOffer::Minimize);
        assert_eq!(launch.finish(false), AfterOffer::KeepWindow);
    }

    #[test]
    fn successful_receipt_survives_later_decline_or_immediate_completion() {
        let mut launch = Launch::OfferOnly;
        launch.accept();
        assert_eq!(launch.finish(false), AfterOffer::Minimize);
        launch.accept();
        assert_eq!(launch.finish(true), AfterOffer::KeepWindow);
    }

    #[test]
    fn closing_an_offer_leaves_an_existing_tray_session_alone() {
        let mut launch = Launch::Interactive;
        assert_eq!(launch.finish(false), AfterOffer::KeepWindow);
        launch.accept();
        assert_eq!(launch.finish(true), AfterOffer::KeepWindow);
    }
}
