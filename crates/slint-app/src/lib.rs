#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "android", test))]
mod background;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod browser_host;
mod queue;
pub use queue::presentation as commands;
mod conditions;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
mod file_icons;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod incoming;
#[cfg(target_os = "ios")]
mod ios;
mod links;
#[cfg(feature = "production")]
mod migration;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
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

use bododownload_engine::Engine;
use slint::ComponentHandle;
use std::path::PathBuf;
#[cfg(target_os = "ios")]
use std::time::Duration;

#[cfg(feature = "gallery")]
mod gallery;
mod lifecycle;
mod schedule;
#[cfg(feature = "gallery")]
pub use gallery::create_gallery;

pub fn create_app(state: PathBuf, downloads: PathBuf) -> Result<App, Box<dyn std::error::Error>> {
    Ok(create_window(state, downloads, false)?.0)
}
/// The folder for downloads without a chosen one, and whether the engine can sort files there.
/// Downloads can be on an unplugged drive, and its BodoDownload folder can be a link or a file.
/// The queue, its other folders and Settings must still open, so adding a file there reports it.
fn default_folder(downloads: PathBuf) -> (PathBuf, bool) {
    let root = match std::fs::create_dir_all(&downloads).and_then(|()| downloads.canonicalize()) {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{} is unavailable: {error}", downloads.display());
            return (downloads, false);
        }
    };
    // The folder can already exist with another capitalization.
    match bododownload_engine::own_folder(&root, "BodoDownload") {
        Ok(folder) => (folder, true),
        Err(error) => {
            eprintln!("Cannot sort files in {}: {error}", root.display());
            (root, false)
        }
    }
}

fn create_window(
    state: PathBuf,
    downloads: PathBuf,
    native: bool,
) -> Result<(App, Engine), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&state)?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    let folders = store_folders::Folders::restore(&state);
    let (downloads, organized) = if platform::MOBILE {
        std::fs::create_dir_all(&downloads)?;
        (downloads.canonicalize()?, true)
    } else {
        default_folder(downloads)
    };
    #[cfg(target_os = "android")]
    let engine = android::engine(|publisher| {
        Engine::open_organized(state.clone(), &downloads, organized, Some(publisher))
    })?;
    #[cfg(not(target_os = "android"))]
    let engine = if organized {
        Engine::open_organized(state.clone(), &downloads, platform::MOBILE, None)?
    } else {
        Engine::open(state.clone())?
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    engine.mark_finished_files(platform::mark_download);
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    FOLDERS.with(|slot| {
        let _ = slot.set(folders.for_queue(&engine, network::receiving_folder(&state)));
    });
    let app = App::new()?;
    #[cfg(target_os = "ios")]
    if native {
        ios::connect(&app, &downloads, &state, &engine)?;
    }
    #[cfg(target_os = "android")]
    android::connect(&app)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = native;
    file_icons::connect(&app, &engine);
    links::connect(&app, engine.clone());
    #[cfg(feature = "production")]
    if native && !cfg!(debug_assertions) {
        updates::connect(&app, engine.clone(), &state);
    }
    let weak = app.as_weak();
    app.global::<Session>().on_open_privacy(move || {
        if platform::open_link("https://bododownload.com/privacy/").is_err() {
            if let Some(app) = weak.upgrade() {
                app.global::<Session>()
                    .invoke_act(ActionId::Notify, "Couldn’t open the privacy policy.".into());
            }
        }
    });
    let preferences = preferences::PreferenceStore::open(&app, state.join("flow-preferences.json"));
    engine.set_default_connections(app.global::<Session>().get_connections() as usize)?;
    schedule::connect(&app, engine.clone(), native);
    if !native {
        engine.start_queued()?;
    }
    queue::connect(&app, engine.clone(), downloads.clone(), preferences);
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
    lifecycle::connect(&app, &engine, native);
    Ok((app, engine))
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
    #[cfg(any(desktop_updater, test))]
    pub static RESTART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(all(desktop_updater, feature = "production"))]
pub use updates::update_directory;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_with_startup(|| {})
}

/// Desktop launchers hide stderr. Explain why the app did not open.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn show_startup_error(error: &(dyn std::error::Error + 'static)) {
    // Setup holds instance.lock while it replaces the app. A dialog would keep
    // the executable in use and stop that update (ERROR_SHARING_VIOLATION).
    let updating = cfg!(windows)
        && error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.raw_os_error() == Some(32));
    // The browser handles an offer that could not be shown.
    if updating || desktop::offer_only() {
        return;
    }
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("BodoDownload could not start")
        .set_description(error.to_string())
        .show();
}

/// Add every panic, with where it happened and a backtrace, to crash.log in the app's data folder.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn log_panics(state: PathBuf) {
    use std::io::Write;
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(&state);
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(state.join("crash.log"))
        {
            let _ = writeln!(
                log,
                "{} v{} thread {:?}: {info}\n{}\n",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                env!("BODO_APP_VERSION"),
                std::thread::current().name().unwrap_or("unnamed"),
                std::backtrace::Backtrace::force_capture(),
            );
        }
        default(info);
    }));
}

pub fn run_with_startup(startup: impl FnOnce()) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(code) = browser_host::run_native_host_from_args() {
        std::process::exit(code);
    }
    let (state, downloads) = platform::directories()?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if !cfg!(debug_assertions) {
        log_panics(state.clone());
    }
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
    #[cfg(target_os = "android")]
    let runtime = android::runtime()?;
    #[cfg(not(target_os = "android"))]
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let _entered = runtime.enter();
    // An earlier window of this process already did this and holds the queue open.
    #[cfg(target_os = "android")]
    let reopened = android::has_queue();
    #[cfg(not(target_os = "android"))]
    let reopened = false;
    #[cfg(feature = "production")]
    if (platform::MOBILE || !cfg!(debug_assertions)) && !reopened {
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
    {
        let ended = app.run();
        app.global::<Session>().invoke_stop_tasks();
        ended?;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    app.global::<Session>()
        .invoke_browser(crate::BrowserAction::Quit);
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
    slint::android::init_with_event_listener(app, android::window_event)
        .expect("Android window unavailable");
    if let Err(error) = run() {
        eprintln!("BodoDownload could not start: {error}");
    }
    android::disconnect();
    platform::ANDROID.with(|slot| *slot.borrow_mut() = None);
}
