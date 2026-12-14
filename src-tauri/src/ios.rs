//! A completed queue ID is the only way the webview can trigger a Files export.
use std::{
    ffi::{c_char, CString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use tauri::AppHandle;
use tokio::sync::oneshot;

type Export = extern "C" fn(*const c_char, extern "C" fn(i32));
type ExcludeFromBackup = extern "C" fn(*const c_char) -> bool;
static FILES: OnceLock<(Export, ExcludeFromBackup)> = OnceLock::new();
static PENDING: Mutex<Option<oneshot::Sender<i32>>> = Mutex::new(None);

// Registered by main.mm before starting Tauri. The Swift entry points copy
// the path synchronously, before returning to Rust.
#[no_mangle]
pub extern "C" fn bodo_register_files(export: Export, exclude: ExcludeFromBackup) {
    let _ = FILES.set((export, exclude));
}

fn path_string(path: &Path) -> Result<CString, String> {
    CString::new(path.to_str().ok_or("Invalid file name.")?)
        .map_err(|_| "Invalid file name.".into())
}

pub(crate) fn exclude_from_backup(directory: &Path) -> Result<(), String> {
    let (_, exclude) = FILES.get().ok_or("Files integration unavailable.")?;
    if !exclude(path_string(directory)?.as_ptr()) {
        return Err("Could not exclude downloads from device backups.".into());
    }
    Ok(())
}

extern "C" fn finished(result: i32) {
    if let Some(reply) = PENDING.lock().unwrap().take() {
        let _ = reply.send(result);
    }
}

pub(crate) async fn save_copy(app: AppHandle, source: PathBuf) -> Result<bool, String> {
    let (export, _) = FILES.get().ok_or("Files integration unavailable.")?;
    if source.parent() != Some(crate::paths::download_directory(&app)?.as_path())
        || source.is_symlink()
    {
        return Err("Only a file in app storage can be exported.".into());
    }
    let file = path_string(&source)?;
    let (reply, result) = oneshot::channel();
    {
        let mut pending = PENDING.lock().unwrap();
        if pending.is_some() {
            return Err("Finish saving the other file first.".into());
        }
        *pending = Some(reply);
    }
    export(file.as_ptr(), finished);
    match result.await {
        Ok(1) => Ok(true),
        Ok(0) => Ok(false),
        _ => Err("Could not open Files. Try again.".into()),
    }
}
