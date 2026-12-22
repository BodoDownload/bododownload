use bododownload_update_policy::{
    take_pending, target, Artifact, Feed, Result, Target, FEED, KEY, STORE,
};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::{fs, path::PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

#[cfg(target_os = "macos")]
fn writable(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: path is NUL-terminated and remains live throughout access().
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

pub(super) fn supported() -> bool {
    if cfg!(debug_assertions) || STORE.is_some_and(|s| !s.is_empty()) {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use tauri::utils::{config::BundleType, platform::bundle_type};
        bundle_type() == Some(BundleType::Nsis)
    }
    #[cfg(target_os = "macos")]
    {
        // Leave read-only installations to a manual download. The updater
        // otherwise falls back to asking for administrator privileges.
        std::env::current_exe().is_ok_and(|exe| {
            exe.ancestors().nth(3).is_some_and(|bundle| {
                bundle.extension().is_some_and(|s| s == "app")
                    && writable(bundle)
                    && bundle.parent().is_some_and(writable)
            }) && !exe.starts_with("/Volumes")
                && !exe
                    .components()
                    .any(|part| part.as_os_str() == "AppTranslocation")
        })
    }
}

pub(super) fn cache(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_cache_dir()?.join("updates"))
}

pub(super) fn restored(
    app: &AppHandle,
    feed: &Feed,
    target: Target,
    artifact: &Artifact,
) -> Result<Update> {
    // Restoring this exact response avoids a second lookup racing a new release.
    // Tauri also requires the signed package version to match the manifest.
    let update = app
        .updater_builder()
        .pubkey(KEY.ok_or("Missing update key")?.trim())
        .target(target.key)
        .endpoints(vec![FEED.parse()?])?
        .build()?
        .restore_update(serde_json::from_str(&feed.body)?)?
        .ok_or("No new version")?;
    if update.download_url.as_str() != artifact.url || update.signature != artifact.signature {
        return Err("Mismatched update target".into());
    }
    Ok(update)
}

// Called before the queue, LAN handoff or any transfers start. Return true
// only if a successful installation needs the launcher to restart the app.
pub(super) fn install_pending(app: &AppHandle) -> Result<bool> {
    if !supported() || std::env::args_os().any(|arg| arg == "--browser-offer") {
        return Ok(false);
    }
    let Some(key) = KEY.filter(|key| !key.is_empty()) else {
        return Ok(false);
    };
    let Some(target) = target(std::env::consts::OS, std::env::consts::ARCH) else {
        return Ok(false);
    };
    let directory = cache(app)?;
    let Some((feed, package)) = take_pending(&directory)? else {
        return Ok(false);
    };
    let release = feed.parse(Some(key))?;
    let Some(artifact) = release.available(&app.package_info().version, target) else {
        return Ok(false);
    };
    let update = restored(app, &feed, target, artifact)?;
    fs::write(directory.join("attempted"), &update.version)?;
    #[cfg(windows)]
    bododownload_update_policy::unpack_setup_in(&directory);
    // install() re-verifies the package bytes and signed version. NSIS handles
    // restarting Windows itself, macOS needs the app to relaunch explicitly.
    update.install(&package)?;
    Ok(cfg!(target_os = "macos"))
}
