#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "../../../src-tauri/src/browser_host.rs"]
mod browser_host;
pub mod commands;
mod conditions;
mod controller;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
mod file_icons;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "../../../src-tauri/src/incoming.rs"]
mod incoming;
#[cfg(target_os = "ios")]
mod ios;
mod links;
#[cfg(feature = "production")]
mod migration;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
#[path = "../../../src-tauri/src/store_folders.rs"]
mod store_folders;
#[cfg(feature = "production")]
mod updates;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
thread_local! {
    static FOLDERS: std::cell::OnceCell<store_folders::Folders> = const { std::cell::OnceCell::new() };
}
#[cfg(target_os = "macos")]
mod macos;
mod models;
mod network;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod offer;
mod platform;
mod preferences;
pub mod projection;
#[cfg(windows)]
mod windows;
slint::include_modules!();

use bododownload_engine::{DownloadState, Engine};
use slint::{CloseRequestResponse, ComponentHandle};
use std::{path::PathBuf, time::Duration};

/// Run production controls against in-memory settings without opening a queue.
#[cfg(feature = "gallery")]
pub fn create_gallery() -> Result<Gallery, slint::PlatformError> {
    let gallery = Gallery::new()?;
    let session = gallery.global::<Session>();
    session.set_sample(true);
    session.set_limit(3);
    session.set_streams(session.get_connections());
    session.set_preview_name("Field recordings.zip".into());
    session.set_detail(Transfer {
        id: "sample".into(),
        state: "Completed".into(),
        title: "Field guide".into(),
        tail: ".pdf".into(),
        extension: "PDF".into(),
        category: "Documents".into(),
        kind: "Document".into(),
        size: "8 MB".into(),
        ..Default::default()
    });
    let weak = gallery.as_weak();
    conditions::connect_editor(&session, move |policy| {
        if let Some(gallery) = weak.upgrade() {
            conditions::show_policy(&gallery.global::<Session>(), policy);
        }
    });
    let weak = gallery.as_weak();
    session.on_act(move |key, value| {
        if let Some(gallery) = weak.upgrade() {
            let session = gallery.global::<Session>();
            match key.as_str() {
                "menu" => session.invoke_announce("More actions for Field guide.pdf".into(), false),
                "reveal" => session.invoke_announce("Show in folder · Documents".into(), false),
                "focus-file" => session.set_focused_file(value),
                "open" => session.invoke_announce("Open Field guide.pdf".into(), false),
                "toggle" => {
                    let mut item = session.get_detail();
                    item.selected = !item.selected;
                    session.set_detail(item);
                }
                "limit" => session.set_limit(value.parse().unwrap_or(session.get_limit())),
                "speed" => {
                    session.set_speed_limit(value.parse().unwrap_or(session.get_speed_limit()))
                }
                _ => (),
            }
        }
    });
    Ok(gallery)
}

pub fn create_app(state: PathBuf, downloads: PathBuf) -> Result<App, Box<dyn std::error::Error>> {
    Ok(create_window(state, downloads, false)?.0)
}
fn create_window(
    state: PathBuf,
    downloads: PathBuf,
    native: bool,
) -> Result<(App, Engine), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&state)?;
    std::fs::create_dir_all(&downloads)?;
    let downloads = downloads.canonicalize()?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    let folders = store_folders::Folders::restore(&state);
    let downloads = if platform::MOBILE {
        downloads
    } else {
        let root = downloads.join("BodoDownload");
        std::fs::create_dir_all(&root)?;
        if root.canonicalize()? != root {
            return Err("The download folder is a link.".into());
        }
        root
    };
    #[cfg(target_os = "android")]
    let publisher = Some(android::publisher()?);
    #[cfg(not(target_os = "android"))]
    let publisher = None;
    let engine = Engine::open_organized(state.clone(), &downloads, platform::MOBILE, publisher)?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    FOLDERS.with(|slot| {
        let _ = slot.set(folders.for_queue(&engine));
    });
    let app = App::new()?;
    #[cfg(target_os = "ios")]
    if native {
        ios::connect(&app, &downloads, &state, &engine)?;
    }
    #[cfg(target_os = "android")]
    {
        let listener = android::connect(&app, engine.clone())?;
        app.global::<Session>()
            .on_stop_notifications(move || listener.abort());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = native;
    file_icons::connect(&app, &engine);
    links::connect(&app, engine.clone());
    #[cfg(feature = "production")]
    if native && !cfg!(debug_assertions) {
        updates::connect(&app, engine.clone(), &state);
    }
    conditions::connect(&app, engine.clone(), native);
    if !native {
        engine.start_queued()?;
    }
    controller::connect(
        &app,
        engine.clone(),
        downloads.clone(),
        state.join("flow-preferences.json"),
    );
    network::connect(&app, engine.clone(), &state, downloads);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if native {
        desktop::connect(&app, &state, engine.clone())?;
    }
    #[cfg(target_os = "macos")]
    if native {
        macos::connect(&app, engine.clone());
    }
    #[cfg(windows)]
    if native {
        if let Err(error) = windows::connect(&app, &engine) {
            eprintln!("Could not create the notification icon: {error}");
        }
    }
    let weak = app.as_weak();
    let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quit_engine = engine.clone();
    app.global::<Session>().on_request_quit(move || {
        if let Some(app) = weak.upgrade() {
            let s = app.global::<Session>();
            if s.get_busy() || s.get_accepting() {
                return false;
            }
            // Quit ends the undo window. Commit confirmed removals before
            // checkpointing, or the deleted rows would return at next launch.
            if s.get_undo() && !s.invoke_finish_removal() {
                return false;
            }
        }
        if closing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return false;
        }
        // Freeze dispatch before the idle check so a queued transfer cannot
        // start between the user's Quit and the final installer handoff.
        quit_engine.suspend_dispatch();
        if !quit_engine.has_running_transfers() {
            if slint::quit_event_loop().is_ok() {
                return true;
            }
            closing.store(false, std::sync::atomic::Ordering::Release);
            quit_engine.resume_dispatch();
            return false;
        }
        let closing = closing.clone();
        let workers = quit_engine.clone();
        let weak = weak.clone();
        tokio::spawn(async move {
            let result = checkpoint(&workers).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                if !result || slint::quit_event_loop().is_err() {
                    #[cfg(all(
                        dev_updater,
                        feature = "production",
                        any(windows, target_os = "macos")
                    ))]
                    updates::dev::cancel_restart(&app);
                    closing.store(false, std::sync::atomic::Ordering::Release);
                    workers.resume_dispatch();
                    let _ = app.show();
                    app.global::<Session>().invoke_act(
                        "error".into(),
                        "Could not safely stop all downloads. Try closing again.".into(),
                    );
                }
            });
        });
        true
    });
    let weak = app.as_weak();
    app.window().on_close_requested(move || {
        let Some(app) = weak.upgrade() else {
            return CloseRequestResponse::HideWindow;
        };
        let s = app.global::<Session>();
        #[cfg(target_os = "macos")]
        if native {
            return CloseRequestResponse::HideWindow;
        }
        #[cfg(windows)]
        if native && windows::installed() {
            return CloseRequestResponse::HideWindow;
        }
        s.invoke_request_quit();
        CloseRequestResponse::KeepWindowShown
    });
    Ok((app, engine))
}

async fn checkpoint(engine: &Engine) -> bool {
    let Ok(ids) = engine.checkpoint_before_exit() else {
        return false;
    };
    let wait = async {
        while engine.has_running_transfers() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .is_ok()
        && ids.iter().all(|id| match engine.download(id) {
            Ok(d) => {
                matches!(
                    d.state,
                    DownloadState::Paused | DownloadState::Completed | DownloadState::Canceled
                ) && d.error.is_none()
            }
            Err(bododownload_engine::Error::NotFound | bododownload_engine::Error::Removing) => {
                true
            }
            _ => false,
        })
}

#[cfg(all(target_os = "ios", feature = "production"))]
#[no_mangle]
pub extern "C" fn start_app() {
    if let Err(error) = run() {
        eprintln!("BodoDownload could not start: {error}");
        std::process::exit(1);
    }
}

thread_local! {
    pub static CAN_INSTALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(desktop_updater)]
    pub static RESTART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(all(desktop_updater, feature = "production"))]
pub use updates::update_directory;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_with_startup(|| {})
}

pub fn run_with_startup(startup: impl FnOnce()) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(code) = browser_host::run_native_host_from_args() {
        std::process::exit(code);
    }
    let (state, downloads) = platform::directories()?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let Some(_owner) = desktop::acquire(&state)?
    else {
        return Ok(());
    };
    startup();
    #[cfg(desktop_updater)]
    if RESTART.get() {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let _entered = runtime.enter();
    #[cfg(feature = "production")]
    if platform::MOBILE || !cfg!(debug_assertions) {
        migration::prepare(&state)?;
    }
    let (app, _engine) = create_window(state.clone(), downloads, true)?;
    #[cfg(target_os = "ios")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        unsafe extern "C" {
            fn bodo_register_view(view: *mut std::ffi::c_void);
        }
        app.show()?;
        let weak = app.as_weak();
        // Winit makes the raw UIKit handle available during the first event dispatch.
        slint::Timer::single_shot(Duration::ZERO, move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let handle = app.window().window_handle();
            if let Ok(native) = handle.window_handle() {
                if let RawWindowHandle::UiKit(view) = native.as_raw() {
                    unsafe {
                        bodo_register_view(view.ui_view.as_ptr());
                    }
                }
            };
        });
        slint::run_event_loop()?;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if !desktop::offer_only() {
            app.show()?;
        }
        slint::run_event_loop_until_quit()?;
    }
    #[cfg(target_os = "android")]
    app.run()?;
    #[cfg(target_os = "android")]
    {
        app.global::<Session>().invoke_stop_notifications();
        android::disconnect();
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    app.global::<Session>().invoke_browser("quit".into());
    #[cfg(all(dev_updater, feature = "production", any(windows, target_os = "macos")))]
    {
        // Merely hiding to the tray never leaves the event loop. Only an
        // idle shutdown can hand a staged Dev installer to the OS.
        let idle = !_engine.has_running_transfers() && !_engine.has_transfer_work();
        drop(app);
        drop(_engine);
        drop(_entered);
        drop(runtime);
        // Hold instance.lock through verification and handoff. A second launch
        // must not clean the staged file while this process still needs it.
        if idle {
            if let Err(error) = updates::dev::finish(&state) {
                eprintln!("Cannot install staged Dev update: {error}");
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    platform::ANDROID.with(|slot| *slot.borrow_mut() = Some(app.clone()));
    slint::android::init(app).expect("Android window unavailable");
    if let Err(error) = run() {
        eprintln!("BodoDownload could not start: {error}");
    }
    platform::ANDROID.with(|slot| *slot.borrow_mut() = None);
}
