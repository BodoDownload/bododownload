use std::path::PathBuf;
use std::time::Duration;

use bododownload_engine::{DownloadState, Engine};
use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder as PluginBuilder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime, Url};
use tokio::sync::Mutex;

struct AndroidIntegration<R: Runtime> {
    handle: PluginHandle<R>,
    monitoring: Mutex<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveCopyArgs {
    source: String,
    file_name: String,
}

#[derive(Deserialize)]
struct SaveCopyResult {
    saved: bool,
}

#[derive(Deserialize)]
struct SharedLink {
    url: Option<String>,
}

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    PluginBuilder::new("bododownload-storage")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("com.bybodo.bododownload", "DownloadStoragePlugin")?;
            app.manage(AndroidIntegration {
                handle,
                monitoring: Mutex::new(false),
            });
            Ok(())
        })
        .build()
}

pub(crate) async fn save_copy(app: AppHandle, source: PathBuf) -> Result<bool, String> {
    let directory = crate::paths::download_directory(&app)?
        .canonicalize()
        .map_err(|_| "App storage could not be opened.")?;
    let source = source
        .canonicalize()
        .map_err(|_| "The file has been moved or deleted.")?;
    if source.parent() != Some(directory.as_path()) {
        return Err("The downloaded file is outside app storage.".into());
    }
    let file_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("The file name could not be opened.")?
        .to_owned();
    let args = SaveCopyArgs {
        source: source.into_os_string().into_string().map_err(|_| "The file could not be opened.")?,
        file_name,
    };
    let handle = app.state::<AndroidIntegration<tauri::Wry>>().handle.clone();
    handle
        .run_mobile_plugin_async::<SaveCopyResult>("saveCopy", args)
        .await
        .map(|result| result.saved)
        .map_err(|error| error.to_string())
}

pub(crate) async fn take_shared_link(app: &AppHandle) -> Result<Option<String>, String> {
    let handle = app.state::<AndroidIntegration<tauri::Wry>>().handle.clone();
    let result = handle
        .run_mobile_plugin_async::<SharedLink>("takeSharedLink", ())
        .await
        .map_err(|error| error.to_string())?;
    let url = result.url.as_deref().and_then(|url| Url::parse(url).ok());
    Ok(url.and_then(|url| {
        (matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none())
        .then(|| url.to_string())
    }))
}

pub(crate) fn keep_transfers_active(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let native = app.state::<AndroidIntegration<tauri::Wry>>();
        let engine = app.state::<Engine>();
        {
            let mut monitoring = native.monitoring.lock().await;
            if *monitoring || !has_active_transfers(&engine) {
                return;
            }
            if let Err(error) = native.handle.run_mobile_plugin_async::<()>("beginTransfers", ()).await {
                eprintln!("Could not start the Android transfer notification: {error}");
                return;
            }
            *monitoring = true;
        }

        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut monitoring = native.monitoring.lock().await;
            if !has_active_transfers(&engine) {
                if let Err(error) = native.handle.run_mobile_plugin_async::<()>("endTransfers", ()).await {
                    eprintln!("Could not stop the Android transfer notification: {error}");
                }
                *monitoring = false;
                break;
            }
        }
    });
}

fn has_active_transfers(engine: &Engine) -> bool {
    engine.list().into_iter().any(|download| {
        matches!(
            download.state,
            DownloadState::Queued
                | DownloadState::Preparing
                | DownloadState::Downloading
                | DownloadState::Pausing
                | DownloadState::Finalizing
        )
    })
}
