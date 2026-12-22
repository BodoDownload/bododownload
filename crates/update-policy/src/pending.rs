//! Atomic exchange between the download worker and the next process.
#[cfg(all(feature = "desktop-updater", any(windows, target_os = "macos")))]
use super::{Artifact, Release, Version};
use super::{Feed, Result, FEED_LIMIT};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;
pub const PACKAGE_LIMIT: usize = 128 * 1024 * 1024;

// A single atomic rename publishes both the signed metadata and the bytes.
// JSON escaping guarantees a one-line header, even for formatted manifests.
pub fn persist(directory: &Path, feed: &Feed, package: &[u8]) -> Result<()> {
    fs::create_dir_all(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, feed)?;
    file.write_all(b"\n")?;
    file.write_all(package)?;
    file.as_file().sync_all()?;
    file.persist(directory.join("pending"))?;
    Ok(())
}

fn header(file: &mut BufReader<File>) -> Result<Feed> {
    let mut header = Vec::new();
    file.by_ref()
        .take((3 * FEED_LIMIT) as u64)
        .read_until(b'\n', &mut header)?;
    if header.last() != Some(&b'\n') {
        return Err("Invalid update header".into());
    }
    Ok(serde_json::from_slice(&header)?)
}

/// Whether this exact package already waits for the next launch. Its bytes are
/// verified again before installing, so comparing the signed metadata is enough.
#[cfg(all(feature = "desktop-updater", any(windows, target_os = "macos")))]
pub fn is_pending(directory: &Path, key: &str, version: &Version, artifact: &Artifact) -> bool {
    let saved = || -> Result<Release> {
        let file = File::open(directory.join("pending"))?;
        header(&mut BufReader::new(file))?.parse(Some(key))
    };
    saved().is_ok_and(|release| {
        release.version == *version
            && release
                .platforms
                .values()
                .any(|item| item.url == artifact.url && item.signature == artifact.signature)
    })
}

/// Remove what an interrupted write or a finished Windows setup left behind.
/// Only the owner of instance.lock may call this, before staging anything.
pub fn clean_leftovers(directory: &Path) {
    let Ok(entries) = directory.read_dir() else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // A setup that just reopened the app can still be running. Windows
        // keeps its file, and the next start removes it.
        if kind.is_dir() && name.contains("-updater-") {
            let _ = fs::remove_dir_all(entry.path());
        } else if kind.is_file() && name.starts_with(".tmp") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Tauri never deletes the folder it unpacks a Windows setup into, because this
/// process exits before setup finishes. Keep it where clean_leftovers looks.
#[cfg(windows)]
pub fn unpack_setup_in(directory: &Path) {
    let _ = tempfile::env::override_temp_dir(directory);
}

pub fn take_pending(directory: &Path) -> Result<Option<(Feed, Vec<u8>)>> {
    let path = directory.join("pending");
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut file = BufReader::new(File::open(&path)?);
    // Consume once, before attempting installation. Crashes must never loop at startup.
    fs::remove_file(path)?;
    let feed = header(&mut file)?;
    let mut package = Vec::new();
    file.take(PACKAGE_LIMIT as u64 + 1)
        .read_to_end(&mut package)?;
    if package.is_empty() || package.len() > PACKAGE_LIMIT {
        return Err("Invalid update size".into());
    }
    Ok(Some((feed, package)))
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
    fn startup_removes_old_setups_and_interrupted_writes_only() {
        let dir = tempfile::tempdir().unwrap();
        let setup = dir.path().join("BodoDownload-1.2.0-updater-a1B2c3");
        fs::create_dir(&setup).unwrap();
        fs::write(setup.join("BodoDownload-1.2.0-installer.exe"), b"setup").unwrap();
        fs::write(dir.path().join(".tmpa1B2c3"), b"partial").unwrap();
        fs::create_dir(dir.path().join("other")).unwrap();
        fs::write(dir.path().join("attempted"), "1.2.0").unwrap();
        fs::write(dir.path().join("pending"), b"staged").unwrap();
        clean_leftovers(dir.path());
        let mut left = dir
            .path()
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, ["attempted", "other", "pending"]);
        clean_leftovers(&dir.path().join("missing"));
    }

    #[test]
    fn corrupt_cache_cannot_loop_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("pending"), b"junk").unwrap();
        assert!(take_pending(dir.path()).is_err());
        assert!(take_pending(dir.path()).unwrap().is_none());
    }
}
