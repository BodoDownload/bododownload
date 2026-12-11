use std::path::PathBuf;

use bododownload_engine::AddRequest;
use tauri::{App, AppHandle, Manager};

pub(crate) fn state_directory(app: &App) -> tauri::Result<PathBuf> {
    // Keep local development and smoke tests out of the installed app's queue.
    #[cfg(all(debug_assertions, not(any(target_os = "android", target_os = "ios"))))]
    if let Some(path) = std::env::var_os("BODODOWNLOAD_DEV_DATA_DIR") {
        return Ok(path.into());
    }

    app.path().app_local_data_dir()
}

#[cfg(target_os = "android")]
pub(crate) fn download_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_local_data_dir()
        .map_err(|error| error.to_string())?
        .join("downloads");
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn download_directory(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().download_dir().map_err(|error| error.to_string())
}

#[cfg(target_os = "android")]
pub(crate) fn prepare_download_request(app: &AppHandle, mut request: AddRequest) -> Result<AddRequest, String> {
    request.directory = download_directory(app)?
        .into_os_string()
        .into_string()
        .map_err(|_| "App storage could not be opened.")?;
    Ok(request)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn prepare_download_request(_app: &AppHandle, request: AddRequest) -> Result<AddRequest, String> {
    Ok(request)
}
