//! Windows queue window. Keep the engine, LAN, browser inbox, notifications and
//! updater in the Tauri process even when no WebView has been created yet.
use super::{Inbox, OFFER_WINDOW};
use crate::{paths, updates};
use bododownload_engine::{DownloadState, Engine, Error};
use bododownload_native::{NativeWindow, Panel};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder, Window, Wry,
};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preferences {
    enabled: bool,
    theme_id: String,
    appearance: String,
    resolved: String,
    connections: u8,
}

impl Preferences {
    fn valid(&self) -> bool {
        let known_theme = |id: &str| {
            matches!(
                id,
                "lime"
                    | "lime-night"
                    | "paper"
                    | "terminal"
                    | "ember"
                    | "ocean"
                    | "grape"
                    | "sakura"
                    | "contrast"
                    | "aurora"
                    | "nebula"
                    | "deepsea"
                    | "sorbet"
                    | "citrus"
                    | "dune"
                    | "mono"
                    | "monodark"
                    | "graphite"
                    | "eink"
            )
        };
        known_theme(&self.theme_id)
            && known_theme(&self.resolved)
            && matches!(self.appearance.as_str(), "auto" | "dark" | "light")
            && (1..=64).contains(&self.connections)
    }
}

// This path must be available before Tauri creates its configured windows.
fn preferences_path(identifier: &str) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("BODODOWNLOAD_DEV_DATA_DIR") {
        return Some(PathBuf::from(dir).join("native-queue.json"));
    }
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join(identifier)
            .join("native-queue.json"),
    )
}

fn saved(identifier: &str) -> Option<Preferences> {
    let file = std::fs::File::open(preferences_path(identifier)?).ok()?;
    if file.metadata().ok()?.len() > 1024 {
        return None;
    }
    serde_json::from_reader(file.take(1024))
        .ok()
        .filter(Preferences::valid)
}

// The full app mirrors its current theme and connection limit on mount and
// whenever preferences change. Refresh the queue only after the atomic write.
#[tauri::command]
pub(crate) fn native_queue_preferences(
    window: Window,
    settings: Option<Preferences>,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("Use the main window to change Settings.".into());
    }
    let app = window.app_handle();
    let identifier = &app.config().identifier;
    let old = saved(identifier);
    let Some(settings) = settings else {
        return Ok(old.is_some_and(|prefs| prefs.enabled));
    };
    if !settings.valid() {
        return Err("Invalid Windows queue settings.".into());
    }
    if old.as_ref() != Some(&settings) {
        let path =
            preferences_path(identifier).ok_or("Could not locate the app data directory.")?;
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, &settings).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        file.persist(path).map_err(|e| e.error.to_string())?;
        refresh(app);
    }
    Ok(settings.enabled)
}

fn requested(args: &[String], enabled: bool) -> bool {
    let has = |value: &str| args.iter().any(|arg| arg == value);
    !has("--full-app") && (has("--native") || enabled)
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
    Refresh,
    Minimize,
    ExitIfIdle,
}

impl Launch {
    fn accept(&mut self) {
        if *self == Self::OfferOnly {
            *self = Self::Accepted;
        }
    }

    fn activate(&mut self) -> bool {
        std::mem::replace(self, Self::Interactive) != Self::Interactive
    }

    fn finish(&mut self, work: bool) -> AfterOffer {
        match self {
            Self::Interactive => AfterOffer::Refresh,
            Self::OfferOnly if !work => AfterOffer::ExitIfIdle,
            _ => {
                *self = Self::Interactive;
                AfterOffer::Minimize
            }
        }
    }
}

pub(crate) fn configure(mut context: tauri::Context<Wry>) -> tauri::Context<Wry> {
    let enabled = saved(&context.config().identifier).is_some_and(|prefs| prefs.enabled);
    if requested(&std::env::args().collect::<Vec<_>>(), enabled) {
        if let Some(main) = context
            .config_mut()
            .app
            .windows
            .iter_mut()
            .find(|w| w.label == "main")
        {
            main.create = false;
        }
    }
    context
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub(crate) enum Request {
    Settings,
    Add(String),
    Select,
    Ready,
    Details(String),
    FullApp,
}

struct Bridge {
    window: NativeWindow,
    launch: Mutex<Launch>,
    pending: Mutex<Option<Request>>,
    live: AtomicBool,
    required: AtomicBool,
    checked: Mutex<Option<Instant>>,
}

#[tauri::command]
pub(crate) fn take_native_panel(window: Window) -> Option<Request> {
    if window.label() != "main" {
        return None;
    }
    let bridge = window.try_state::<Bridge>()?;
    let request = bridge.pending.lock().ok()?.take();
    request
}

#[tauri::command]
pub(crate) fn return_to_queue(window: Window) {
    if window.label() != "main" {
        return;
    }
    if let Some(bridge) = window.try_state::<Bridge>() {
        if bridge.live.load(Ordering::Acquire) && !bridge.required.load(Ordering::Acquire) {
            let _ = window.close();
        }
    }
}

// The configured 1240 × 820 client area can put the bottom controls under
// the taskbar. Account for the real title bar and borders at this monitor's DPI.
fn fit_main(main: &WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = main.current_monitor()? else {
        return Ok(());
    };
    let area = monitor.work_area();
    let outside = main.outer_size()?;
    let inside = main.inner_size()?;
    let w = outside.width.min(area.size.width);
    let h = outside.height.min(area.size.height);
    let width = w
        .saturating_sub(outside.width.saturating_sub(inside.width))
        .max(1);
    let height = h
        .saturating_sub(outside.height.saturating_sub(inside.height))
        .max(1);
    if width < inside.width || height < inside.height {
        let dpi = monitor.scale_factor();
        main.set_min_size(Some(tauri::PhysicalSize::new(
            width.min((620. * dpi) as u32),
            height.min((480. * dpi) as u32),
        )))?;
        main.set_size(tauri::PhysicalSize::new(width, height))?;
    }
    let position = main.outer_position()?;
    let x = area.position.x;
    let y = area.position.y;
    main.set_position(tauri::PhysicalPosition::new(
        position.x.clamp(x, x + (area.size.width - w) as i32),
        position.y.clamp(y, y + (area.size.height - h) as i32),
    ))
}

fn ensure_main(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(main) = app.get_webview_window("main") {
        return Ok(main);
    }
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .expect("main window configuration");
    let main = WebviewWindowBuilder::from_config(app, config)?.build()?;
    let _ = fit_main(&main);
    Ok(main)
}

pub(crate) fn present(app: &AppHandle, request: Request) {
    let bridge = app.state::<Bridge>();
    // A cold WebView may not have installed the listener yet. The main page
    // drains this slot immediately after listening and again on each event.
    *bridge.pending.lock().expect("panel request") = Some(request);
    match ensure_main(app) {
        Ok(main) => {
            let _ = main.unminimize();
            if main.show().is_ok() {
                bridge.window.hide();
                let _ = main.set_focus();
                let _ = main.emit("native-queue-panel", ());
            }
        }
        Err(error) => {
            eprintln!("Could not open the full app: {error}");
            if bridge.required.load(Ordering::Acquire) {
                bridge.window.close();
            }
        }
    }
}

pub(crate) fn setup(app: &AppHandle, offer_only: bool) -> tauri::Result<()> {
    if let Some(main) = app.get_webview_window("main") {
        let _ = fit_main(&main);
        return Ok(());
    }
    let handle = app.clone();
    let started = paths::download_directory(app).and_then(|directory| {
        bododownload_native::start(
            app.state::<Engine>().inner().clone(),
            tauri::async_runtime::handle().inner().clone(),
            directory,
            preferences_path(&app.config().identifier),
            !offer_only,
            move |panel| {
                let app = handle.clone();
                let _ = handle.run_on_main_thread(move || route(&app, panel));
            },
        )
    });
    let window = match started {
        Ok(window) => window,
        Err(error) => {
            eprintln!("Windows queue unavailable, opening the full app: {error}");
            ensure_main(app)?;
            return Ok(());
        }
    };
    app.manage(Bridge {
        window,
        launch: Mutex::new(if offer_only {
            Launch::OfferOnly
        } else {
            Launch::Interactive
        }),
        pending: Mutex::default(),
        live: AtomicBool::new(true),
        required: AtomicBool::new(false),
        checked: Mutex::default(),
    });
    if !offer_only {
        watch_updates(app.clone());
    }
    Ok(())
}

pub(crate) fn accepted_offer(app: &AppHandle) {
    if let Some(bridge) = app.try_state::<Bridge>() {
        bridge.launch.lock().expect("queue launch").accept();
    }
}

pub(crate) fn finish_offers(app: &AppHandle) -> bool {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return false;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return false;
    }
    if *bridge.launch.lock().expect("queue launch") == Launch::Interactive {
        bridge.window.refresh();
        return true;
    }
    // A native X can race a Start click. Wait for its actual receipt or
    // rollback, then recheck the inbox in case another offer has arrived.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let inbox = app.state::<Inbox>();
        drop(inbox.admission.lock().await);
        // Cancel marks a job immediately, then its worker releases the staging
        // file. Let it finish without holding up a new browser admission.
        let engine = app.state::<Engine>();
        if engine.has_running_transfers() && engine.active_transfers().is_empty() {
            let mut ended = engine.transfer_events();
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                while engine.has_running_transfers() && engine.active_transfers().is_empty() {
                    if ended.recv().await.is_err() {
                        break;
                    }
                }
            })
            .await;
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let inbox = handle.state::<Inbox>();
            if !inbox.idle(false) {
                return;
            }
            let bridge = handle.state::<Bridge>();
            let work = super::has_queue_work(&handle);
            let action = bridge.launch.lock().expect("queue launch").finish(work);
            match action {
                AfterOffer::Refresh => bridge.window.refresh(),
                AfterOffer::Minimize => {
                    bridge.window.minimize();
                    watch_updates(handle.clone());
                }
                AfterOffer::ExitIfIdle => {
                    if inbox.idle(true) {
                        handle.exit(0);
                    }
                }
            }
        });
    });
    true
}

fn route(app: &AppHandle, panel: Panel) {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return;
    }
    let request = match panel {
        Panel::Settings | Panel::Theme => Request::Settings,
        Panel::Add(url) => Request::Add(url),
        Panel::Ready => Request::Ready,
        Panel::Details(id) => Request::Details(id),
        Panel::Select => Request::Select,
        Panel::FullApp => Request::FullApp,
        Panel::Update(version) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<updates::Updates>();
                if let Err(message) = updates::accept_native_update(&app, &state, &version) {
                    let bridge = app.state::<Bridge>();
                    if bridge.live.load(Ordering::Acquire) {
                        bridge.window.notify(message);
                    }
                }
            });
            return;
        }
        Panel::Closed => {
            bridge.live.store(false, Ordering::Release);
            // Keep an existing app or a live Chrome receipt in charge of exit.
            if app.get_webview_window("main").is_some()
                || app.get_webview_window(OFFER_WINDOW).is_some()
                || !app.state::<Inbox>().idle(false)
            {
                present(app, Request::FullApp);
            } else {
                shutdown(app.clone());
            }
            return;
        }
    };
    present(app, request);
}

pub(crate) fn observe_receiver(app: AppHandle, mut accepted: tokio::sync::watch::Receiver<()>) {
    // The receiver can be restored before desktop setup. Look up the native
    // handle after each admission. A stopped LAN host closes this channel.
    tauri::async_runtime::spawn(async move {
        while accepted.changed().await.is_ok() {
            refresh(&app);
        }
    });
}

pub(crate) fn refresh(app: &AppHandle) -> bool {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return false;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return false;
    }
    bridge.window.refresh();
    true
}

pub(crate) fn show(app: &AppHandle, full: bool) -> bool {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return false;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return false;
    }
    // A second launch while a Chrome offer is pending takes ownership of the
    // queue. Finishing that offer can no longer minimize or quit this window.
    if bridge.launch.lock().expect("queue launch").activate() {
        watch_updates(app.clone());
    }
    if full || bridge.required.load(Ordering::Acquire) {
        present(app, Request::FullApp);
    } else if app.get_webview_window("main").is_none() {
        bridge.window.refresh();
        bridge.window.show();
    } else {
        return false;
    }
    true
}

pub(crate) fn run_event(app: &AppHandle, event: RunEvent) {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return;
    }
    match event {
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == "main" && !bridge.required.load(Ordering::Acquire) => {
            bridge.window.refresh();
            bridge.window.show();
        }
        // The native HWND is not in Tauri's WebView window registry. Closing
        // the last WebView must not implicitly quit an open native queue.
        RunEvent::ExitRequested {
            code: None, api, ..
        } if !bridge.required.load(Ordering::Acquire) => {
            api.prevent_exit();
        }
        RunEvent::Exit => bridge.window.close(),
        _ => {}
    }
}

// An open WebView runs its own check. Both paths share the same signed
// offer and only required upgrades automatically open the full app.
fn watch_updates(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let state = app.state::<Bridge>();
            if !state.live.load(Ordering::Acquire) {
                return;
            }
            if app.get_webview_window("main").is_none() {
                let _ =
                    updates::check_for_update(app.clone(), app.state::<updates::Updates>()).await;
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

pub(crate) fn recently_checked(app: &AppHandle) -> bool {
    app.try_state::<Bridge>().is_some_and(|bridge| {
        bridge.checked.lock().is_ok_and(|checked| {
            checked.is_some_and(|time| time.elapsed() < Duration::from_secs(5 * 60))
        })
    })
}

pub(crate) fn live(app: &AppHandle) -> bool {
    app.try_state::<Bridge>()
        .is_some_and(|bridge| bridge.live.load(Ordering::Acquire))
}

pub(crate) fn checked(app: &AppHandle, version: Option<String>, staged: bool, required: bool) {
    let Some(bridge) = app.try_state::<Bridge>() else {
        return;
    };
    if !bridge.live.load(Ordering::Acquire) {
        return;
    }
    *bridge.checked.lock().expect("update time") = Some(Instant::now());
    bridge.required.store(required, Ordering::Release);
    if !required {
        bridge.window.offer_update(version, staged);
        return;
    }
    bridge.window.offer_update(None, false);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let bridge = handle.state::<Bridge>();
        // A panel may have opened while the result was on the event queue.
        if bridge.live.load(Ordering::Acquire)
            && bridge.required.load(Ordering::Acquire)
            && handle.get_webview_window("main").is_none()
        {
            present(&handle, Request::FullApp);
        }
    });
}

fn shutdown(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let engine = app.state::<Engine>().inner().clone();
        engine.suspend_dispatch();
        let snapshot = engine.clone();
        let checkpoint =
            tauri::async_runtime::spawn_blocking(move || snapshot.checkpoint_before_exit()).await;
        if let Ok(Ok(ids)) = checkpoint {
            let stopped = tokio::time::timeout(Duration::from_secs(15), async {
                while engine.has_running_transfers() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .is_ok();
            if stopped
                && ids.iter().all(|id| match engine.download(id) {
                    Ok(item) => {
                        matches!(
                            item.state,
                            DownloadState::Paused
                                | DownloadState::Completed
                                | DownloadState::Canceled
                        ) && item.error.is_none()
                    }
                    Err(Error::NotFound | Error::Removing) => true,
                    Err(_) => false,
                })
                && app.state::<Inbox>().idle(true)
            {
                app.exit(0);
                return;
            }
        }
        engine.resume_dispatch();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || present(&handle, Request::FullApp));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_launch_is_opt_in_and_explicit_overrides_win() {
        assert!(!requested(&[], false));
        assert!(requested(&[], true));
        assert!(requested(&["--native".into()], false));
        assert!(!requested(&["--browser-offer".into()], false));
        assert!(requested(&["--browser-offer".into()], true));
        assert!(requested(
            &["--browser-offer".into(), "--native".into()],
            false
        ));
        assert!(!requested(&["--full-app".into()], true));
    }

    #[test]
    fn cold_decline_exits_only_without_existing_work() {
        let mut launch = Launch::OfferOnly;
        assert_eq!(launch.finish(false), AfterOffer::ExitIfIdle);
        assert_eq!(launch.finish(true), AfterOffer::Minimize);
        assert_eq!(launch.finish(false), AfterOffer::Refresh);
    }

    #[test]
    fn successful_receipt_survives_later_decline_or_immediate_completion() {
        let mut launch = Launch::OfferOnly;
        launch.accept();
        assert_eq!(launch.finish(false), AfterOffer::Minimize);
        launch.accept();
        assert_eq!(launch.finish(true), AfterOffer::Refresh);
    }

    #[test]
    fn explicit_launch_during_an_offer_keeps_the_queue_visible() {
        for mut launch in [Launch::OfferOnly, Launch::Accepted] {
            assert!(launch.activate());
            assert!(!launch.activate());
            assert_eq!(launch.finish(false), AfterOffer::Refresh);
        }
    }

    #[test]
    fn preferences_are_bounded_and_only_accept_known_themes() {
        let mut prefs = Preferences {
            enabled: true,
            theme_id: "lime".into(),
            appearance: "auto".into(),
            resolved: "lime-night".into(),
            connections: 8,
        };
        assert!(prefs.valid());
        prefs.connections = 65;
        assert!(!prefs.valid());
        prefs.connections = 1;
        prefs.resolved = "../theme".into();
        assert!(!prefs.valid());
    }
}
