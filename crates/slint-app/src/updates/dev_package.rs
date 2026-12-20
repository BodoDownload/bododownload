//! Never trust the mirror, its suggested filename or paths inside a ZIP.
//! The expected size and SHA-256 come from a separate GitHub API connection.
use super::{
    dev_feed::{Update, MAX_BYTES},
    Client, Result,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

fn directory(state: &Path, build: u64) -> Result<PathBuf> {
    let root = state.join("dev-updates");
    let destination = root.join(build.to_string());
    for path in [&root, &destination] {
        if let Err(e) = fs::create_dir(path) {
            if e.kind() != io::ErrorKind::AlreadyExists || !path.symlink_metadata()?.is_dir() {
                return Err(e.into());
            }
        }
    }
    Ok(destination)
}

// Only remove installers this app staged. Leave the current handoff intact
// until a later launch, since Android may read its URI asynchronously.
pub(super) fn clean(state: &Path) {
    let root = state.join("dev-updates");
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(entries) = root.read_dir() else { return };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || entry.file_name().to_string_lossy().parse::<u64>().is_err()
        {
            continue;
        }
        for suffix in ["-setup.exe", ".dmg", ".deb", ".apk"] {
            let _ = fs::remove_file(entry.path().join(format!("BodoDownload-Dev{suffix}")));
        }
        let _ = fs::remove_dir(entry.path());
    }
}

fn extract(mut archive: NamedTempFile, dir: &Path, update: &Update) -> Result<PathBuf> {
    let file = archive.as_file_mut();
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(file, &mut hash)? != update.bytes
        || format!("{:x}", hash.finalize()) != update.digest
    {
        return Err("Dev update checksum mismatch".into());
    }
    file.rewind()?;
    let mut zip = zip::ZipArchive::new(file)?;
    if zip.len() != 1 {
        return Err("Expected a single installer".into());
    }
    let item = zip.by_index(0)?;
    let name = item.name()?;
    let size = item.size();
    let suffix = update.package.suffix;
    if !item.is_file()
        || item.is_symlink()
        || item.encrypted()
        || !(1..=MAX_BYTES).contains(&size)
        || name.contains(['/', '\\', ':', '\0'])
        || !name.ends_with(suffix)
        || item.enclosed_name().is_none()
    {
        return Err("Unexpected installer in development ZIP".into());
    }
    let mut staged = NamedTempFile::new_in(dir)?;
    if io::copy(&mut item.take(size + 1), &mut staged)? != size {
        return Err("Invalid installer size".into());
    }
    staged.as_file().sync_all()?;
    // NSIS looks for an existing bododownload-dev.exe process. Never give
    // the installer the same case-insensitive basename as the running app.
    let suffix = if suffix == ".exe" {
        "-setup.exe"
    } else {
        suffix
    };
    let destination = dir.join(format!("BodoDownload-Dev{suffix}"));
    staged.persist(&destination)?;
    Ok(destination)
}

pub(super) async fn download(update: Update, state: PathBuf) -> Result<PathBuf> {
    let dir = directory(&state, update.build)?;
    let mut archive = NamedTempFile::new_in(&dir)?;
    // GitHub requires credentials for its ZIP endpoint. This public mirror
    // redirects to a short-lived artifact URL. No account or token is sent.
    let client = Client::builder()
        .https_only(true)
        .user_agent("BodoDownload-Dev")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or_default();
            if attempt.previous().len() < 5
                && attempt.url().scheme() == "https"
                && (host.ends_with(".blob.core.windows.net")
                    || host.ends_with(".githubusercontent.com")
                    || host == "github.com")
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let url = format!(
        "https://nightly.link/BodoDownload/bododownload/actions/artifacts/{}.zip",
        update.id
    );
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(180))
        .send()
        .await?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|length| length != update.bytes)
    {
        return Err("Dev update unavailable".into());
    }
    let mut remaining = update.bytes;
    while let Some(chunk) = response.chunk().await? {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .ok_or("Oversized Dev update")?;
        archive.write_all(&chunk)?;
    }
    if remaining != 0 {
        return Err("Incomplete Dev update".into());
    }
    tokio::task::spawn_blocking(move || extract(archive, &dir, &update)).await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::dev_feed;

    fn fixture(names: &[&str]) -> (NamedTempFile, Update) {
        let mut zip = zip::ZipWriter::new(NamedTempFile::new().unwrap());
        for name in names {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"unexecutable test fixture").unwrap();
        }
        let archive = zip.finish().unwrap();
        let data = fs::read(archive.path()).unwrap();
        let update = Update {
            build: 4,
            package: dev_feed::target("windows", "x86_64").unwrap(),
            id: 7,
            run: 3,
            bytes: data.len() as u64,
            digest: format!("{:x}", Sha256::digest(data)),
        };
        (archive, update)
    }

    #[test]
    fn verifies_bytes_before_extracting_a_single_native_package() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = directory(tmp.path(), 4).unwrap();
        for names in [
            &["unrelated.apk"][..],
            &["folder/test.exe"],
            &["a.exe", "b.exe"],
            &["../test.exe"],
        ] {
            let (file, update) = fixture(names);
            assert!(extract(file, &dir, &update).is_err(), "{names:?}");
        }
        let (file, mut update) = fixture(&["installer.exe"]);
        update.digest = "0".repeat(64);
        assert!(extract(file, &dir, &update).is_err());
        assert_eq!(dir.read_dir().unwrap().count(), 0);
        let (file, update) = fixture(&["BodoDownload Dev_0.1.4_x64-setup.exe"]);
        let saved = extract(file, &dir, &update).unwrap();
        assert_eq!(saved, dir.join("BodoDownload-Dev-setup.exe"));
        assert_eq!(fs::read(&saved).unwrap(), b"unexecutable test fixture");
        fs::write(dir.join("other"), "keep").unwrap();
        clean(tmp.path());
        assert!(!saved.exists());
        assert!(dir.join("other").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_update_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), tmp.path().join("dev-updates")).unwrap();
        assert!(directory(tmp.path(), 4).is_err());
        assert!(!other.path().join("4").exists());
    }

    #[tokio::test]
    #[ignore = "explicit network check against the public tester artifacts"]
    async fn verify_live_dev_packages_without_installing() {
        let tmp = tempfile::tempdir().unwrap();
        for (os, arch) in [
            ("windows", "x86_64"),
            ("macos", "aarch64"),
            ("linux", "aarch64"),
            ("android", "aarch64"),
        ] {
            let package = dev_feed::target(os, arch).unwrap();
            let update = dev_feed::check(1, package).await.unwrap().unwrap();
            println!(
                "Checking {os} Dev build {} (run {})",
                update.build, update.run
            );
            let path = download(update, tmp.path().to_owned()).await.unwrap();
            assert!(path.metadata().unwrap().len() > 0);
        }
    }
}
