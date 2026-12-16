use std::path::PathBuf;
use std::time::Duration;

use bododownload_engine::Engine;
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

#[derive(Serialize)]
struct LocalNetworkArgs {
    ask: bool,
}

#[derive(Deserialize)]
struct LocalNetwork {
    granted: bool,
}

#[derive(Deserialize)]
struct SharedLink {
    url: Option<String>,
}

pub(crate) async fn installed_from_play(app: &AppHandle) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Source {
        play: bool,
    }
    let handle = app.state::<AndroidIntegration<tauri::Wry>>().handle.clone();
    handle
        .run_mobile_plugin_async::<Source>("installSource", ())
        .await
        .map(|source| source.play)
        .map_err(|error| error.to_string())
}

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    PluginBuilder::new("bododownload-storage")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("com.bododownload.client", "DownloadStoragePlugin")?;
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
        source: source
            .into_os_string()
            .into_string()
            .map_err(|_| "The file could not be opened.")?,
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

#[derive(Serialize)]
struct SystemBarsArgs {
    background: String,
    dark: bool,
}

/// Paints the Android status and navigation bars with the app's theme.
#[tauri::command]
pub(crate) async fn set_system_bars(
    app: AppHandle,
    background: String,
    dark: bool,
) -> Result<(), String> {
    let hex = background.strip_prefix('#').unwrap_or_default();
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("The theme colour could not be read.".into());
    }
    let handle = app.state::<AndroidIntegration<tauri::Wry>>().handle.clone();
    handle
        .run_mobile_plugin_async::<()>("setSystemBars", SystemBarsArgs { background, dark })
        .await
        .map_err(|error| error.to_string())
}

/// Keeps downloads running when the user swipes BodoDownload away from Recents.
pub(crate) fn run_event(app: &AppHandle, event: tauri::RunEvent) {
    match event {
        // Removing the app from Recents destroys its only window. While a download runs, the
        // foreground service keeps the process alive, so the app stays alive with it.
        tauri::RunEvent::ExitRequested { code: None, api, .. }
            if app.state::<Engine>().has_transfer_work() =>
        {
            api.prevent_exit();
        }
        // Opened again while the process stayed alive: attach a window to the new activity,
        // or it stays blank.
        tauri::RunEvent::ActivityRequested { activity_id, .. } => {
            let Some(config) = app.config().app.windows.first().cloned() else {
                return;
            };
            if let Err(error) = tauri::WebviewWindowBuilder::from_config(app, &config)
                .and_then(|builder| builder.activity_id(activity_id).build())
            {
                eprintln!("Could not reopen the BodoDownload window: {error}");
            }
        }
        _ => {}
    }
}

pub(crate) fn keep_transfers_active(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let native = app.state::<AndroidIntegration<tauri::Wry>>();
        let engine = app.state::<Engine>();
        {
            let mut monitoring = native.monitoring.lock().await;
            if *monitoring || !engine.has_transfer_work() {
                return;
            }
            if let Err(error) = native
                .handle
                .run_mobile_plugin_async::<()>("beginTransfers", ())
                .await
            {
                eprintln!("Could not start the Android transfer notification: {error}");
                return;
            }
            *monitoring = true;
        }

        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut monitoring = native.monitoring.lock().await;
            if !engine.has_transfer_work() {
                if let Err(error) = native
                    .handle
                    .run_mobile_plugin_async::<()>("endTransfers", ())
                    .await
                {
                    eprintln!("Could not stop the Android transfer notification: {error}");
                }
                *monitoring = false;
                break;
            }
        }
    });
}

/// Whether BodoDownload may reach paired computers. Android 17 keeps apps off the local network
/// until the person allows it; `ask` shows the system dialog when Android still offers it. Older
/// Android versions always allow it.
pub(crate) async fn local_network(app: &AppHandle, ask: bool) -> bool {
    let handle = app.state::<AndroidIntegration<tauri::Wry>>().handle.clone();
    handle
        .run_mobile_plugin_async::<LocalNetwork>("localNetwork", LocalNetworkArgs { ask })
        .await
        // An older build of the Android side has no answer; let the connection decide.
        .map_or(true, |answer| answer.granted)
}
