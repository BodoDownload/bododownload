use crate::{model::Record, DownloadState, Error, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

const QUEUE_VERSION: u32 = 1;

#[derive(Serialize)]
struct QueueRef<'a> {
    version: u32,
    downloads: &'a [Record],
}

#[derive(Deserialize)]
struct Queue {
    version: u32,
    downloads: Vec<Record>,
}

pub(crate) struct Store {
    directory: PathBuf,
    _lock: File,
}

impl Store {
    pub(crate) fn open(directory: PathBuf) -> Result<(Self, Vec<Record>)> {
        fs::create_dir_all(&directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("queue.lock"))?;
        FileExt::try_lock_exclusive(&lock).map_err(|error| {
            if matches!(error.kind(), std::io::ErrorKind::WouldBlock)
                || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
            {
                Error::QueueInUse
            } else {
                Error::Io(error)
            }
        })?;
        let store = Self {
            directory,
            _lock: lock,
        };
        let mut downloads = match File::open(store.directory.join("queue.json")) {
            Ok(file) => {
                let queue: Queue = serde_json::from_reader(BufReader::new(file))?;
                if queue.version != QUEUE_VERSION {
                    return Err(Error::InvalidQueueVersion(queue.version));
                }
                queue.downloads
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let mut changed = false;
        for record in &mut downloads {
            let download = &mut record.download;
            download.speed_bps = 0;
            download.connections = 0;

            if download.state == DownloadState::Finalizing && stage_is_published(record) {
                sync_directory(Path::new(&record.download.directory))?;
                record.download.state = DownloadState::Completed;
                record.download.error = None;
                changed = true;
            } else if matches!(
                record.download.state,
                DownloadState::Queued
                    | DownloadState::Preparing
                    | DownloadState::Downloading
                    | DownloadState::Pausing
                    | DownloadState::Finalizing
            ) {
                record.download.state = DownloadState::Paused;
                changed = true;
            }
        }
        if changed {
            store.save(&downloads)?;
        }
        for record in &downloads {
            if record.download.state == DownloadState::Completed && stage_is_published(record) {
                let _ = fs::remove_file(stage_path(record));
            }
            if record.download.state == DownloadState::Canceled {
                let _ = remove_stage(record);
            }
        }
        Ok((store, downloads))
    }

    pub(crate) fn save(&self, downloads: &[Record]) -> Result<()> {
        let mut staging = tempfile::NamedTempFile::new_in(&self.directory)?;
        {
            let mut writer = BufWriter::with_capacity(64 * 1024, staging.as_file_mut());
            serde_json::to_writer(
                &mut writer,
                &QueueRef {
                    version: QUEUE_VERSION,
                    downloads,
                },
            )?;
            writer.flush()?;
        }
        staging.as_file().sync_all()?;
        staging
            .persist(self.directory.join("queue.json"))
            .map_err(|error| error.error)?;
        sync_directory(&self.directory)?;
        Ok(())
    }
}

pub(crate) fn stage_path(record: &Record) -> PathBuf {
    Path::new(&record.download.directory).join(format!(".bododownload-{}.part", record.download.id))
}

pub(crate) fn final_path(record: &Record) -> PathBuf {
    Path::new(&record.download.directory).join(&record.download.file_name)
}

pub(crate) fn stage_is_published(record: &Record) -> bool {
    let stage = stage_path(record);
    let final_file = final_path(record);
    #[cfg(any(target_os = "android", all(test, unix)))]
    if record.ready_to_publish
        && fs::symlink_metadata(&stage)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        && record.publication_identity.is_some_and(|expected| {
            expected.length == record.download.bytes_written
                && read_publication_identity(&final_file).is_ok_and(|actual| actual == expected)
        })
    {
        return true;
    }
    std::fs::symlink_metadata(&stage).is_ok_and(|metadata| metadata.file_type().is_file())
        && std::fs::symlink_metadata(&final_file)
            .is_ok_and(|metadata| metadata.file_type().is_file())
        && same_file::is_same_file(stage, final_file).unwrap_or(false)
}

#[cfg(any(target_os = "android", all(test, unix)))]
pub(crate) fn read_publication_identity(path: &Path) -> Result<crate::model::PublicationIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(Error::InvalidStage);
    }
    Ok(crate::model::PublicationIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        length: metadata.len(),
    })
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) fn rename_no_replace(stage: &Path, output: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    const RENAME_NOREPLACE: libc::c_uint = 1;
    let stage =
        CString::new(stage.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let output =
        CString::new(output.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // The Android libc wrapper requires API 30. The kernel syscall accepts these live C strings.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            stage.as_ptr(),
            libc::AT_FDCWD,
            output.as_ptr(),
            RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn remove_stage(record: &Record) -> Result<()> {
    match fs::remove_file(stage_path(record)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
pub(crate) fn sync_directory(directory: &Path) -> std::io::Result<()> {
    File::open(directory)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_directory(_directory: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::Download;

    fn journaled_file(directory: &Path) -> Record {
        let mut record = Record {
            download: Download {
                id: "2c01c93b-23a0-4c1f-b5f9-dde7e7a0cb49".to_owned(),
                url: "https://example.com/file.bin".to_owned(),
                file_name: "file.bin".to_owned(),
                directory: directory.to_str().unwrap().to_owned(),
                state: DownloadState::Finalizing,
                bytes_written: 5,
                total_bytes: Some(5),
                speed_bps: 0,
                connections: 0,
                error: None,
                segments: Vec::new(),
            },
            requested_connections: 1,
            expected_length: None,
            remote: None,
            validator: None,
            ready_to_publish: true,
            publication_identity: None,
        };
        fs::write(stage_path(&record), b"alpha").unwrap();
        record.publication_identity =
            Some(read_publication_identity(&stage_path(&record)).unwrap());
        record
    }

    #[test]
    fn recovery_completes_a_rename_already_performed() {
        let queue = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(queue.path().to_owned()).unwrap();
        let record = journaled_file(directory.path());
        store.save(std::slice::from_ref(&record)).unwrap();
        fs::rename(stage_path(&record), final_path(&record)).unwrap();
        drop(store);

        let (_, records) = Store::open(queue.path().to_owned()).unwrap();
        assert_eq!(records[0].download.state, DownloadState::Completed);
        assert_eq!(fs::read(final_path(&records[0])).unwrap(), b"alpha");
    }

    #[test]
    fn recovery_keeps_an_unrelated_file_with_the_same_length() {
        let queue = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(queue.path().to_owned()).unwrap();
        let record = journaled_file(directory.path());
        store.save(std::slice::from_ref(&record)).unwrap();
        fs::rename(stage_path(&record), directory.path().join("elsewhere")).unwrap();
        fs::write(final_path(&record), b"other").unwrap();
        drop(store);

        let (_, records) = Store::open(queue.path().to_owned()).unwrap();
        assert_eq!(records[0].download.state, DownloadState::Paused);
        assert_eq!(fs::read(final_path(&records[0])).unwrap(), b"other");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_rename_does_not_overwrite_an_existing_destination() {
        let directory = tempfile::tempdir().unwrap();
        let record = journaled_file(directory.path());
        let stage = stage_path(&record);
        let output = final_path(&record);
        fs::write(&output, b"other").unwrap();

        let error = rename_no_replace(&stage, &output).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(stage).unwrap(), b"alpha");
        assert_eq!(fs::read(output).unwrap(), b"other");
    }
}
