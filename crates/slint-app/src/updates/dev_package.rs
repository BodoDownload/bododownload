//! Never trust the mirror, its suggested filename or paths inside a ZIP.
//! The expected size and SHA-256 come from a separate GitHub API connection.
use super::{
    dev_feed::{Update, MAX_BYTES},
    Result,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const TEMPORARY: &str = ".bodo-dev-";

fn temporary(dir: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new().prefix(TEMPORARY).tempfile_in(dir)
}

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
        // A process killed during a download leaves its temporary files here.
        // Earlier builds named them .tmp.
        for file in entry.path().read_dir().into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if file.file_type().is_ok_and(|t| t.is_file())
                && (name.starts_with(TEMPORARY) || name.starts_with(".tmp"))
            {
                let _ = fs::remove_file(file.path());
            }
        }
        let _ = fs::remove_dir(entry.path());
    }
}

// The ZIP is authenticated by the signed manifest. Keep the uncompressed
// digest in memory so replacing a staged installer cannot change what runs.
#[derive(Clone)]
pub(super) struct Staged {
    pub(super) path: PathBuf,
    pub(super) digest: [u8; 32],
}

fn checksum(file: &mut fs::File) -> io::Result<[u8; 32]> {
    file.rewind()?;
    let mut hash = Sha256::new();
    io::copy(&mut file.take(MAX_BYTES + 1), &mut hash)?;
    Ok(hash.finalize().into())
}

impl Staged {
    pub(super) fn verified_path(&self) -> io::Result<&Path> {
        let meta = self.path.symlink_metadata()?;
        if !meta.is_file()
            || !(1..=MAX_BYTES).contains(&meta.len())
            || checksum(&mut fs::File::open(&self.path)?)? != self.digest
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Dev installer changed",
            ));
        }
        Ok(&self.path)
    }
}

fn extract(mut archive: NamedTempFile, dir: &Path, update: &Update) -> Result<Staged> {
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
    let mut staged = temporary(dir)?;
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
    let digest = checksum(staged.as_file_mut())?;
    staged.persist(&destination)?;
    Ok(Staged {
        path: destination,
        digest,
    })
}

pub(super) async fn download(update: Update, state: PathBuf) -> Result<Staged> {
    let dir = directory(&state, update.build)?;
    let mut archive = temporary(&dir)?;
    let mut response = super::dev_feed::mirror(&update).await?;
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
        let staged = extract(file, &dir, &update).unwrap();
        let saved = staged.verified_path().unwrap();
        assert_eq!(saved, dir.join("BodoDownload-Dev-setup.exe"));
        assert_eq!(fs::read(saved).unwrap(), b"unexecutable test fixture");
        fs::write(saved, b"changed after staging").unwrap();
        assert!(staged.verified_path().is_err());
        fs::write(dir.join("other"), "keep").unwrap();
        // Keep both files as a killed process would.
        temporary(&dir).unwrap().keep().unwrap();
        fs::write(dir.join(".tmpa1B2c3"), "earlier build").unwrap();
        clean(tmp.path());
        assert!(!saved.exists());
        assert!(dir.join("other").exists());
        assert_eq!(dir.read_dir().unwrap().count(), 1);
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
            ("linux", "x86_64"),
            ("android", "aarch64"),
        ] {
            let package = dev_feed::target(os, arch).unwrap();
            let update = dev_feed::check(1, package).await.unwrap().unwrap();
            println!(
                "Checking {os} Dev build {} (run {})",
                update.build, update.run
            );
            let path = download(update, tmp.path().to_owned()).await.unwrap();
            assert!(path.verified_path().unwrap().metadata().unwrap().len() > 0);
        }
    }
}
