use std::path::PathBuf;

use bododownload_engine::{AddRequest, Download, DownloadState, Engine};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::Emitter;
use tauri::{AppHandle, Manager, State};

#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod browser_host;
mod incoming;
mod lan;
mod paths;

#[tauri::command]
fn runtime_platform() -> &'static str {
    std::env::consts::OS
}

#[tauri::command]
fn list_downloads(engine: State<'_, Engine>) -> Vec<Download> {
    engine.list()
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
) -> Result<Option<incoming::IncomingDownload>, String> {
    #[cfg(target_os = "android")]
    {
        return android::take_shared_link(&app).await.map(|url| {
            url.map(|url| incoming::IncomingDownload {
                url,
                file_name: None,
                offer_id: None,
                expires_at_ms: None,
            })
        });
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return Ok(app.state::<incoming::desktop::Inbox>().next());
    #[cfg(target_os = "ios")]
    {
        let _ = app;
        Ok(None)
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
            inbox.restore(offer);
            return Err(error.to_string());
        }
    };
    if let Some(started) = incoming::desktop::wait_for_transfer(&engine, &download.id, &offer).await
    {
        if offer.finish("accepted").is_ok() {
            return Ok(Some(started));
        }
    }
    let _ = engine.cancel(&download.id);
    let _ = offer.finish("declined");
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn decline_browser_download(app: AppHandle, offer_id: String) {
    if let Some(offer) = app.state::<incoming::desktop::Inbox>().claim(&offer_id) {
        let _ = offer.finish("declined");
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
async fn cancel_download(engine: State<'_, Engine>, id: String) -> Result<Download, String> {
    engine.cancel(&id).map_err(|error| error.to_string())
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
        let _ = (app, engine, id);
        Err("Opening downloaded files is unavailable on this platform.".into())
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
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, engine, id);
        Err("Use Show in folder to access the downloaded file.".into())
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = {
        let inbox = incoming::desktop::Inbox::default();
        inbox.receive(&std::env::args().collect::<Vec<_>>());
        builder
            .manage(inbox)
            .plugin(tauri_plugin_single_instance::init(|app, args, _| {
                app.state::<incoming::desktop::Inbox>().receive(&args);
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
                let _ = app.emit("browser-download-offer", ());
            }))
    };
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android::init());
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let directory = paths::state_directory(app)?;
            let engine = Engine::open(directory.clone())?;
            app.manage(engine);
            app.manage(lan::Devices::new(directory));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            runtime_platform,
            list_downloads,
            add_download,
            take_incoming_download,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            accept_browser_download,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            decline_browser_download,
            pause_download,
            resume_download,
            cancel_download,
            default_download_directory,
            show_download,
            save_download_copy,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_start_host,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_stop_host,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_create_invite,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_list_incoming_peers,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            lan::lan_revoke_peer,
            lan::lan_pair_device,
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
        .run(tauri::generate_context!())
        .expect("could not start BodoDownload");
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn run_desktop() {
    if let Some(status) = browser_host::run_native_host_from_args() {
        std::process::exit(status);
    }
    run();
}
