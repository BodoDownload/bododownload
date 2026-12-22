//! Build the previous shell only as an integration fixture. Keep the legacy
//! offer, notification, preference and update tests out of the installed app.
use std::path::PathBuf;

use bododownload_engine::{AddRequest, Download, DownloadState, Engine, QueueMove, Settings};
use tauri::{AppHandle, Manager, State};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod android_notifications;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "../../../crates/slint-app/src/browser_host.rs"]
mod browser_host;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
#[path = "../../../crates/slint-app/src/incoming.rs"]
mod incoming;
#[cfg(target_os = "ios")]
mod ios;
mod lan;
#[cfg(not(target_os = "ios"))]
#[path = "../../../crates/slint-app/src/desktop/notification_batch.rs"]
mod notification_batch;
mod paths;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
#[path = "../../../crates/slint-app/src/store_folders.rs"]
mod store_folders;
mod updates;

#[tauri::command]
fn runtime_platform() -> &'static str {
    std::env::consts::OS
}

#[tauri::command]
fn list_downloads(engine: State<'_, Engine>) -> Vec<Download> {
    engine.list()
}

#[tauri::command]
async fn move_download(
    engine: State<'_, Engine>,
    id: String,
    to: QueueMove,
) -> Result<Vec<Download>, String> {
    engine
        .move_download(&id, to)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn get_settings(engine: State<'_, Engine>) -> Settings {
    engine.settings()
}

#[tauri::command]
async fn set_max_active(
    app: AppHandle,
    engine: State<'_, Engine>,
    count: usize,
) -> Result<Settings, String> {
    #[cfg(not(target_os = "android"))]
    let _ = &app;
    let settings = engine
        .set_max_active(count)
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "android")]
    android::keep_transfers_active(&app);
    Ok(settings)
}

#[tauri::command]
async fn hold_queue(
    app: AppHandle,
    engine: State<'_, Engine>,
    held: bool,
) -> Result<Settings, String> {
    #[cfg(not(target_os = "android"))]
    let _ = &app;
    let settings = engine
        .set_queue_held(held)
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "android")]
    if !held {
        android::keep_transfers_active(&app);
    }
    Ok(settings)
}

#[tauri::command]
async fn set_speed_limit(
    engine: State<'_, Engine>,
    bytes_per_second: Option<u64>,
) -> Result<Settings, String> {
    engine
        .set_speed_limit(bytes_per_second)
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn probe_link(
    engine: State<'_, Engine>,
    url: String,
) -> Result<bododownload_engine::LinkProbe, String> {
    engine
        .probe_link(&url)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn add_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    request: AddRequest,
) -> Result<Download, String> {
    let request = paths::prepare_download_request(&app, request)?;
    let download = engine
        .add(request)
        .await
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "android")]
    android::keep_transfers_active(&app);
    Ok(download)
}

#[tauri::command]
async fn take_incoming_download(
    app: AppHandle,
    window: tauri::Window,
) -> Result<Option<incoming::IncomingDownload>, String> {
    #[cfg(target_os = "android")]
    {
        return android::take_shared_link(&app).await.map(|url| {
            url.map(|url| incoming::IncomingDownload {
                url,
                file_name: None,
                total_bytes: None,
                offer_id: None,
                expires_at_ms: None,
                captured: false,
            })
        });
    }
    // On a computer, browser downloads open in their own small window, not the main one.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return Ok((window.label() == desktop::OFFER_WINDOW)
        .then(|| app.state::<incoming::desktop::Inbox>().next())
        .flatten());
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = window;
    #[cfg(target_os = "ios")]
    {
        let _ = app;
        Ok(None)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn wait_for_browser_offer_end(app: AppHandle, offer_id: String) {
    // Keep a single IPC request open while the offer is visible. Chrome may close
    // the port early if the person resumes the download or disables capture.
    let inbox = app.state::<incoming::desktop::Inbox>();
    while inbox.is_active(&offer_id) {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn accept_browser_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    offer_id: String,
    request: AddRequest,
) -> Result<Option<Download>, String> {
    let mut request = paths::prepare_download_request(&app, request)?;
    let inbox = app.state::<incoming::desktop::Inbox>();
    let _admission = inbox.admission.lock().await;
    let Some(offer) = inbox.claim(&offer_id) else {
        return Ok(None);
    };
    request.url.clone_from(&offer.url);
    let download = match engine
        .add_with_expected_length(request, offer.total_bytes)
        .await
    {
        Ok(download) => download,
        Err(error) => {
            inbox.restore(&offer);
            return Err(error.to_string());
        }
    };
    let accepted = incoming::desktop::acknowledge_transfer(&engine, &download.id, &offer).await;
    #[cfg(windows)]
    if accepted.is_some() {
        desktop::native_queue::accepted_offer(&app);
    }
    Ok(accepted)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn decline_browser_download(app: AppHandle, offer_id: String) {
    if let Some(offer) = app.state::<incoming::desktop::Inbox>().claim(&offer_id) {
        let _ = offer.finish(browser_host::Delivery::Cancelled);
    }
}

#[tauri::command]
async fn pause_download(engine: State<'_, Engine>, id: String) -> Result<Download, String> {
    engine.pause(&id).map_err(|error| error.to_string())
}

#[tauri::command]
async fn resume_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    id: String,
) -> Result<Download, String> {
    #[cfg(not(target_os = "android"))]
    let _ = &app;
    let download = engine.resume(&id).map_err(|error| error.to_string())?;
    #[cfg(target_os = "android")]
    android::keep_transfers_active(&app);
    Ok(download)
}

#[tauri::command]
async fn replace_download_link(
    app: AppHandle,
    engine: State<'_, Engine>,
    id: String,
    url: String,
) -> Result<Download, String> {
    #[cfg(not(target_os = "android"))]
    let _ = &app;
    let download = engine
        .replace_link(&id, &url)
        .await
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "android")]
    android::keep_transfers_active(&app);
    Ok(download)
}

#[tauri::command]
async fn cancel_download(engine: State<'_, Engine>, id: String) -> Result<Download, String> {
    engine.cancel(&id).map_err(|error| error.to_string())
}

#[tauri::command]
async fn remove_download(
    engine: State<'_, Engine>,
    id: String,
    delete_file: bool,
) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        // On phones the file sits in the app's private storage, where nothing else can reach it.
        // Keeping it would only fill the phone, so a phone always deletes its own copy.
        let delete_file = delete_file || cfg!(any(target_os = "android", target_os = "ios"));
        if !delete_file {
            return engine.remove(&id).map_err(|error| error.to_string());
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            engine
                .trash(&id, |path| {
                    trash::delete(path)
                        .map_err(|error| bododownload_engine::Error::Trash(error.to_string()))
                })
                .map_err(|error| error.to_string())
        }
        // Phones have no Trash: the app's private copy is deleted outright.
        // Copies the user saved elsewhere with Save stay where they are.
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            engine
                .trash(&id, |path| {
                    std::fs::remove_file(path).map_err(bododownload_engine::Error::Io)
                })
                .map_err(|error| error.to_string())
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn default_download_directory(app: AppHandle) -> Result<String, String> {
    paths::download_directory(&app)?
        .into_os_string()
        .into_string()
        .map_err(|_| "The Downloads folder cannot be represented in the interface.".into())
}

fn completed_file(engine: &Engine, id: &str) -> Result<PathBuf, String> {
    let download = engine
        .list()
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or("The download could not be found.")?;

    if download.state != DownloadState::Completed {
        return Err("Wait for the download to finish first.".into());
    }

    let path = PathBuf::from(download.directory).join(download.file_name);
    if !path.is_file() {
        return Err("The file has been moved or deleted.".into());
    }
    Ok(path)
}

#[tauri::command]
async fn show_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    id: String,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        return android::save_copy(app, completed_file(&engine, &id)?)
            .await
            .map(|_| ());
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = &app;
        let path = completed_file(&engine, &id)?;
        tauri::async_runtime::spawn_blocking(move || {
            tauri_plugin_opener::reveal_item_in_dir(path).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(target_os = "ios")]
    {
        ios::save_copy(app, completed_file(&engine, &id)?)
            .await
            .map(|_| ())
    }
}

#[tauri::command]
async fn save_download_copy(
    app: AppHandle,
    engine: State<'_, Engine>,
    id: String,
) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        android::save_copy(app, completed_file(&engine, &id)?).await
    }
    #[cfg(target_os = "ios")]
    {
        ios::save_copy(app, completed_file(&engine, &id)?).await
    }
    #[cfg(desktop)]
    {
        let _ = (app, engine, id);
        Err("Use Show in folder to access the downloaded file.".into())
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::test::mock_context(tauri::test::noop_assets());
    #[cfg(windows)]
    let context = desktop::native_queue::configure(context);
    let builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = {
        let inbox = incoming::desktop::Inbox::default();
        inbox.receive(&std::env::args().collect::<Vec<_>>());
        builder
            .manage(inbox)
            .plugin(tauri_plugin_single_instance::init(|app, args, _| {
                // On Windows this runs inside the second launch's WM_COPYDATA, which the main
                // thread also serves while WebView2 builds a window: two downloads at a cold
                // start ran it in the middle of that build and left both windows blank. Only
                // queue the offer here; the windows are handled later on the event loop.
                app.state::<incoming::desktop::Inbox>().receive(&args);
                desktop::second_launch_later(app, args);
            }))
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = desktop::install(builder);
    #[cfg(desktop_updater)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(target_os = "android")]
    let builder = android_notifications::install(builder.plugin(android::init()));
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            updates::setup(app.handle());
            let directory = paths::state_directory(app)?;
            #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
            let folders = store_folders::Folders::restore(&directory);
            #[cfg(not(target_os = "ios"))]
            let engine = Engine::open(directory.clone())?;
            #[cfg(target_os = "ios")]
            let engine = {
                let downloads = paths::download_directory(app.handle())?;
                ios::exclude_from_backup(&downloads)?;
                Engine::open_in_container(directory.clone(), &downloads)?
            };
            #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
            app.manage(folders.for_queue(&engine, None));
            #[cfg(mobile)]
            paths::remove_unlisted_downloads(app.handle(), &engine);
            app.manage(engine.clone());
            app.manage(lan::Devices::new(directory));
            {
                let handle = app.handle().clone();
                let engine = engine.clone();
                tauri::async_runtime::spawn(async move {
                    handle
                        .state::<lan::Devices>()
                        .resume_receiving(&handle, &engine)
                        .await;
                });
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            desktop::setup(app)?;
            #[cfg(any(target_os = "android", windows))]
            let startup_app = app.handle().clone();
            #[cfg(target_os = "android")]
            android_notifications::setup(&startup_app);
            tauri::async_runtime::spawn(async move {
                if let Err(error) = engine.start_queued() {
                    eprintln!("Could not start queued downloads: {error}");
                }
                #[cfg(windows)]
                desktop::native_queue::refresh(&startup_app);
                #[cfg(target_os = "android")]
                android::keep_transfers_active(&startup_app);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            runtime_platform,
            #[cfg(windows)]
            desktop::native_queue::take_native_panel,
            #[cfg(windows)]
            desktop::native_queue::return_to_queue,
            #[cfg(windows)]
            desktop::native_queue::native_queue_preferences,
            updates::check_for_update,
            updates::accept_update,
            list_downloads,
            #[cfg(target_os = "android")]
            android_notifications::get_notification_permission,
            #[cfg(target_os = "android")]
            android_notifications::request_notification_permission,
            #[cfg(target_os = "android")]
            android::set_system_bars,
            move_download,
            get_settings,
            set_max_active,
            hold_queue,
            set_speed_limit,
            probe_link,
            add_download,
            take_incoming_download,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            desktop::browser_connector,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            desktop::open_browser_extension_page,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            desktop::offer_window_done,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            wait_for_browser_offer_end,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            accept_browser_download,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            decline_browser_download,
            pause_download,
            resume_download,
            replace_download_link,
            cancel_download,
            remove_download,
            default_download_directory,
            show_download,
            save_download_copy,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_start_host,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_stop_host,
            lan::lan_create_invite,
            lan::lan_list_incoming_peers,
            lan::lan_revoke_peer,
            lan::lan_pair_device,
            lan::lan_device_name,
            lan::lan_receive_status,
            lan::lan_set_receiving,
            lan::lan_list_devices,
            lan::lan_forget_device,
            lan::lan_device_space,
            lan::lan_probe_download_size,
            lan::lan_send_download,
            lan::lan_remote_download,
            lan::lan_find_local_copy,
            lan::lan_find_peer_copy,
            lan::lan_save_peer_copy,
        ])
        .build(context)
        .expect("could not start BodoDownload")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            desktop::run_event(_app, _event);
            #[cfg(windows)]
            desktop::native_queue::run_event(_app, _event);
            #[cfg(target_os = "android")]
            android::run_event(_app, _event);
        });
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn run_desktop() {
    if let Some(status) = browser_host::run_native_host_from_args() {
        std::process::exit(status);
    }
    log_panics();
    run();
}

/// Appends every panic, with where it happened and a backtrace, to crash.log in the app's data
/// folder (on Windows, %LOCALAPPDATA%\com.bododownload.client), so a crash or a blank window
/// leaves something to read.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn log_panics() {
    use std::io::Write;
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| std::path::PathBuf::from(home).join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        });
    let Some(dir) = base.map(|b| b.join("com.bododownload.client")) else {
        return;
    };
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("crash.log"))
        {
            let thread = std::thread::current();
            let _ = writeln!(
                log,
                "{} v{} thread {:?}: {info}\n{}\n",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                env!("CARGO_PKG_VERSION"),
                thread.name().unwrap_or("unnamed"),
                std::backtrace::Backtrace::force_capture(),
            );
        }
        default(info);
    }));
}
