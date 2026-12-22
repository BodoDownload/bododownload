use std::path::PathBuf;

use bododownload_engine::AddRequest;
use tauri::{App, AppHandle, Manager};

pub(crate) fn state_directory(app: &App) -> tauri::Result<PathBuf> {
    // Keep local development and smoke tests out of the installed app's queue.
    #[cfg(all(debug_assertions, not(any(target_os = "android", target_os = "ios"))))]
    if let Some(path) = std::env::var_os("BODODOWNLOAD_DEV_DATA_DIR") {
        return Ok(path.into());
    }

    let directory = app.path().app_local_data_dir()?;
    #[cfg(desktop)]
    adopt_previous_directory(&directory);
    Ok(directory)
}

/// Builds before 0.1.8 used the app ID `com.bybodo.bododownload`, so their queue and
/// paired devices live in a sibling folder. Move each entry over before the engine opens the
/// folder. The webview may already have created its own data here, so merge, never replace.
#[cfg(desktop)]
fn adopt_previous_directory(directory: &std::path::Path) {
    let Some(previous) = directory
        .parent()
        .map(|parent| parent.join("com.bybodo.bododownload"))
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&previous) else {
        return;
    };
    if let Err(error) = std::fs::create_dir_all(directory) {
        eprintln!("Could not move the previous app data: {error}");
        return;
    }
    for entry in entries.flatten() {
        let target = directory.join(entry.file_name());
        if !target.exists() {
            if let Err(error) = std::fs::rename(entry.path(), &target) {
                eprintln!("Could not move the previous app data: {error}");
            }
        }
    }
    let _ = std::fs::remove_dir(&previous);
}

#[cfg(mobile)]
pub(crate) fn download_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_local_data_dir()
        .map_err(|error| error.to_string())?
        .join("downloads");
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    // iOS may expose /var via a symlink. Store and compare the same canonical
    // path the transfer engine records for a newly queued file.
    #[cfg(target_os = "ios")]
    let directory = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    Ok(directory)
}

#[cfg(desktop)]
pub(crate) fn download_directory(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().download_dir().map_err(|error| error.to_string())
}

#[cfg(mobile)]
pub(crate) fn prepare_download_request(
    app: &AppHandle,
    mut request: AddRequest,
) -> Result<AddRequest, String> {
    request.directory = download_directory(app)?
        .into_os_string()
        .into_string()
        .map_err(|_| "App storage could not be opened.")?;
    Ok(request)
}

#[cfg(desktop)]
pub(crate) fn prepare_download_request(
    _app: &AppHandle,
    request: AddRequest,
) -> Result<AddRequest, String> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if PathBuf::from(&request.directory) != download_directory(_app)? {
        _app.state::<crate::store_folders::Folders>()
            .remember(&request.directory)?;
    }
    Ok(request)
}

/// Phone downloads live in app storage that only this app can reach. A file no list entry
/// points to (older builds could delete an entry but keep its file) can never be opened or
/// deleted again, so it only fills the phone. Run before any download starts.
#[cfg(mobile)]
pub(crate) fn remove_unlisted_downloads(app: &AppHandle, engine: &bododownload_engine::Engine) {
    let Ok(directory) = download_directory(app) else {
        return;
    };
    let listed: std::collections::HashSet<std::ffi::OsString> = engine
        .list()
        .into_iter()
        .flat_map(|download| {
            [
                download.file_name.into(),
                format!(".bododownload-{}.part", download.id).into(),
            ]
        })
        .collect();
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return;
    };
    for entry in entries.flatten() {
        let unlisted = !listed.contains(&entry.file_name());
        if unlisted && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            if let Err(error) = std::fs::remove_file(entry.path()) {
                eprintln!("Could not remove an unlisted download: {error}");
            }
        }
    }
}
