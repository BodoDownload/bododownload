use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};
use tempfile::NamedTempFile;

use super::{fetch, target, Artifact, Client, Feed, Result, Target, FEED, FEED_LIMIT, KEY, STORE};

const PACKAGE_LIMIT: usize = 128 * 1024 * 1024;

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

fn cache(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_cache_dir()?.join("updates"))
}

fn restored(app: &AppHandle, feed: &Feed, target: Target, artifact: &Artifact) -> Result<Update> {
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

pub(super) async fn stage(
    app: &AppHandle,
    client: &Client,
    feed: Feed,
    artifact: &Artifact,
    target: Target,
) -> Result<bool> {
    let update = restored(app, &feed, target, artifact)?;
    let directory = cache(app)?;
    if fs::read_to_string(directory.join("attempted"))
        .is_ok_and(|version| version == update.version)
    {
        return Ok(false);
    }
    let package = fetch(client, &artifact.url, PACKAGE_LIMIT, 180).await?;
    tauri::async_runtime::spawn_blocking(move || {
        update.verify(&package)?;
        persist(&directory, &feed, &package)
    })
    .await??;
    Ok(true)
}

include!("persist.rs");

fn take_pending(directory: &Path) -> Result<Option<(Feed, Vec<u8>)>> {
    let path = directory.join("pending");
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut file = BufReader::new(File::open(&path)?);
    // Consume once, before attempting installation. Crashes must never loop at startup.
    fs::remove_file(path)?;
    let mut header = Vec::new();
    file.by_ref()
        .take((3 * FEED_LIMIT) as u64)
        .read_until(b'\n', &mut header)?;
    if header.last() != Some(&b'\n') {
        return Err("Invalid update header".into());
    }
    let feed: Feed = serde_json::from_slice(&header)?;
    let mut package = Vec::new();
    file.take(PACKAGE_LIMIT as u64 + 1)
        .read_to_end(&mut package)?;
    if package.is_empty() || package.len() > PACKAGE_LIMIT {
        return Err("Invalid update size".into());
    }
    Ok(Some((feed, package)))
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
    // install() re-verifies the package bytes and signed version. NSIS handles
    // restarting Windows itself, macOS needs the app to relaunch explicitly.
    update.install(&package)?;
    Ok(cfg!(target_os = "macos"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_update_is_atomic_and_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed {
            body: "{\n\"version\":\"1.0.0\"\n}".into(),
            signature: "abc".into(),
        };
        persist(dir.path(), &feed, b"previous").unwrap();
        persist(dir.path(), &feed, b"\0\nnew package").unwrap();
        let (saved, bytes) = take_pending(dir.path()).unwrap().unwrap();
        assert_eq!(saved.body, feed.body);
        assert_eq!(saved.signature, feed.signature);
        assert_eq!(bytes, b"\0\nnew package");
        assert!(take_pending(dir.path()).unwrap().is_none());
    }

    #[test]
    fn corrupt_cache_cannot_loop_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("pending"), b"junk").unwrap();
        assert!(take_pending(dir.path()).is_err());
        assert!(take_pending(dir.path()).unwrap().is_none());
    }
}
