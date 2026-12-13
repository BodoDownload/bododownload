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
        // Don't patch developer binaries, mounted disk images or translocated apps.
        std::env::current_exe().is_ok_and(|exe| {
            exe.ancestors()
                .nth(3)
                .is_some_and(|bundle| bundle.extension().is_some_and(|s| s == "app"))
                && !exe.starts_with("/Volumes")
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

// A single atomic rename publishes both the signed metadata and the bytes.
// JSON escaping guarantees a one-line header, even for formatted manifests.
fn persist(directory: &Path, feed: &Feed, package: &[u8]) -> Result<()> {
    fs::create_dir_all(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, feed)?;
    file.write_all(b"\n")?;
    file.write_all(package)?;
    file.as_file().sync_all()?;
    file.persist(directory.join("pending"))?;
    Ok(())
}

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

// Called before the queue, LAN handoff or any transfers start. No network here.
pub(super) fn install_pending(app: &AppHandle) -> Result<()> {
    if !supported()
        || crate::browser_host::offer_from_args(&std::env::args().collect::<Vec<_>>()).is_some()
    {
        return Ok(());
    }
    let Some(key) = KEY.filter(|key| !key.is_empty()) else {
        return Ok(());
    };
    let Some(target) = target(std::env::consts::OS, std::env::consts::ARCH) else {
        return Ok(());
    };
    let directory = cache(app)?;
    let Some((feed, package)) = take_pending(&directory)? else {
        return Ok(());
    };
    let release = feed.parse(Some(key))?;
    let Some(artifact) = release.available(&app.package_info().version, target) else {
        return Ok(());
    };
    let update = restored(app, &feed, target, artifact)?;
    fs::write(directory.join("attempted"), &update.version)?;
    // install() re-verifies the package bytes and signed version. NSIS handles
    // restarting Windows itself, macOS needs the app to relaunch explicitly.
    update.install(&package)?;
    #[cfg(target_os = "macos")]
    app.restart();
    #[cfg(target_os = "windows")]
    Ok(())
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
