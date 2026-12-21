//! Atomic exchange between the download worker and the next process.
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

pub fn take_pending(directory: &Path) -> Result<Option<(Feed, Vec<u8>)>> {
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
