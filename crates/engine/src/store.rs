use crate::{
    model::PublicationIdentity, model::Record, valid_file_name, DownloadErrorCode, DownloadState,
    Error, Result, Settings,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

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
    container: Option<PathBuf>,
    pub(crate) organized: Option<PathBuf>,
    pub(crate) private_stages: Option<PathBuf>,
    pub(crate) publisher: Option<std::sync::Arc<dyn crate::Publisher>>,
    _lock: File,
}

impl Store {
    /// A container shares its storage budget with the queue journal itself.
    /// Reject an oversized transfer before consuming the remaining space.
    pub(crate) fn check_container_space(&self, required: u64) -> Result<()> {
        if let Some(directory) = &self.container {
            let available = fs2::available_space(directory)?;
            if required > available {
                return Err(Error::InsufficientSpace {
                    required,
                    available,
                });
            }
        }
        Ok(())
    }

    pub(crate) fn open(directory: PathBuf) -> Result<(Self, Vec<Record>)> {
        Self::open_at(directory, None)
    }

    pub(crate) fn open_at(
        directory: PathBuf,
        downloads_dir: Option<&Path>,
    ) -> Result<(Self, Vec<Record>)> {
        Self::load(directory, downloads_dir, None, None)
    }

    pub(crate) fn load(
        directory: PathBuf,
        downloads_dir: Option<&Path>,
        organized: Option<PathBuf>,
        publisher: Option<std::sync::Arc<dyn crate::Publisher>>,
    ) -> Result<(Self, Vec<Record>)> {
        fs::create_dir_all(&directory)?;
        let private_stages = if downloads_dir.is_some() && organized.is_some() {
            Some(crate::folders::child(
                &directory.canonicalize()?,
                "downloads",
            )?)
        } else {
            None
        };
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
            container: downloads_dir.map(Path::to_owned),
            private_stages,
            organized,
            publisher,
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
        if let Some(root) = downloads_dir {
            for record in &mut downloads {
                changed |= store.rebind(record, root);
            }
        }
        downloads.retain_mut(|record| {
            if !record.removal_pending {
                return true;
            }
            changed = true;
            record.removal_pending = false;
            // A crash after Trash can leave the intent in the journal. We can finish
            // removing the row once the original directory is available and the file is gone.
            !trash_path(record).is_ok_and(|path| {
                fs::symlink_metadata(path)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            })
        });
        for record in &mut downloads {
            let download = &mut record.download;
            download.speed_bps = 0;
            download.connections = 0;

            if download.state == DownloadState::Finalizing && stage_is_published(record) {
                sync_directory(Path::new(&record.download.directory))?;
                record.download.mark_completed();
                changed = true;
            } else if matches!(
                record.download.state,
                DownloadState::Preparing
                    | DownloadState::Downloading
                    | DownloadState::Pausing
                    | DownloadState::Finalizing
            ) || (record.download.state == DownloadState::Queued
                && record.queue_order.is_none())
            {
                record.download.state = DownloadState::Paused;
                record.queue_order = None;
                record.download.error_code = None;
                changed = true;
            } else if record.download.error_code == Some(DownloadErrorCode::LinkRefreshRequired) {
                if record.download.state != DownloadState::Failed || !record.can_refresh_source() {
                    record.download.error_code = None;
                    changed = true;
                }
            } else if record.download.state == DownloadState::Failed
                && record.download.error_code.is_none()
                && record.download.error.as_ref().is_some_and(|message| {
                    [401, 403, 404, 410]
                        .into_iter()
                        .any(|code| *message == Error::HttpStatus(code).to_string())
                })
                && record.can_refresh_source()
            {
                // Older queues only tagged expired links after the first
                // durable range. Upgrade their exact HTTP errors on load.
                record.download.error_code = Some(DownloadErrorCode::LinkRefreshRequired);
                changed = true;
            }
        }
        // Downloads that quitting paused continue first, in list order, ahead of those waiting.
        let mut resumed = Vec::new();
        for (index, record) in downloads.iter_mut().enumerate() {
            if !record.resume_on_open {
                continue;
            }
            record.resume_on_open = false;
            changed = true;
            if record.download.state == DownloadState::Paused
                && record.download.error_code.is_none()
            {
                record.download.state = DownloadState::Queued;
                resumed.push(index);
            }
        }
        if !resumed.is_empty() {
            let mut waiting: Vec<usize> = (0..downloads.len())
                .filter(|&index| {
                    downloads[index].queue_order.is_some() && !resumed.contains(&index)
                })
                .collect();
            waiting.sort_by_key(|&index| (downloads[index].queue_order, index));
            for (order, index) in resumed.into_iter().chain(waiting).enumerate() {
                downloads[index].queue_order = Some(order);
            }
        }
        if changed {
            store.save(&downloads)?;
        }
        for record in &downloads {
            if record.download.state == DownloadState::Completed
                && (stage_is_published(record)
                    || (store.publisher.is_some()
                        && record.stage_directory.is_some()
                        && record.publication_identity.is_some_and(|expected| {
                            read_publication_identity(&stage_path(record))
                                .is_ok_and(|v| expected.matches(v))
                        })))
            {
                let _ = fs::remove_file(stage_path(record));
            }
            if record.download.state == DownloadState::Canceled || record.has_dead_stage() {
                let _ = remove_stage(record);
            }
        }
        Ok((store, downloads))
    }

    // The OS may relocate a container. Keep only safe single components
    // from a previous install and never recreate folders for historical rows.
    fn rebind(&self, record: &mut Record, root: &Path) -> bool {
        let old = std::mem::take(&mut record.download.directory);
        let mut changed = false;
        let target = if let Some(stages) = &self.private_stages {
            let legacy = record.stage_directory.is_none();
            if legacy {
                record.download.directory = stages.to_string_lossy().into_owned();
            }
            if legacy
                && (record.removal_pending
                    || record.download.state == DownloadState::Completed
                    || (record.ready_to_publish && stage_is_published(record)))
            {
                // Keep files already published by the previous app private.
                stages.clone()
            } else {
                let folder = if legacy {
                    None
                } else {
                    Path::new(&old)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| crate::folders::valid_folder(s))
                };
                if record.stage_directory.as_ref() != Some(stages) {
                    record.stage_directory = Some(stages.clone());
                    changed = true;
                }
                root.join(folder.unwrap_or_else(|| crate::file_folder(&record.download.file_name)))
            }
        } else {
            root.to_owned()
        };
        record.download.directory = target.to_string_lossy().into_owned();
        changed || old != record.download.directory
    }

    pub(crate) fn save(&self, downloads: &[Record]) -> Result<()> {
        self.save_json(
            "queue.json",
            &QueueRef {
                version: QUEUE_VERSION,
                downloads,
            },
        )
    }

    pub(crate) fn load_settings(&self) -> Result<Settings> {
        match File::open(self.directory.join("settings.json")) {
            Ok(file) => serde_json::from_reader::<_, Settings>(BufReader::new(file))?.validate(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn save_settings(&self, settings: Settings) -> Result<()> {
        self.save_json("settings.json", &settings)
    }

    fn save_json(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let mut staging = tempfile::NamedTempFile::new_in(&self.directory)?;
        {
            let mut writer = BufWriter::with_capacity(64 * 1024, staging.as_file_mut());
            serde_json::to_writer(&mut writer, value)?;
            writer.flush()?;
        }
        staging.as_file().sync_all()?;
        let target = self.directory.join(name);
        let mut attempt = 0;
        loop {
            match staging.persist(&target) {
                Ok(_) => break,
                // Windows refuses to replace a file that another process (antivirus, backup,
                // a search indexer) holds open for a moment. Losing that race must not fail a download.
                Err(error)
                    if cfg!(windows)
                        && error.error.kind() == std::io::ErrorKind::PermissionDenied
                        && attempt < 40 =>
                {
                    staging = error.file;
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => return Err(error.error.into()),
            }
        }
        sync_directory(&self.directory)?;
        Ok(())
    }
}

pub(crate) fn stage_path(record: &Record) -> PathBuf {
    record
        .stage_directory
        .as_deref()
        .unwrap_or_else(|| Path::new(&record.download.directory))
        .join(format!(".bododownload-{}.part", record.download.id))
}

pub(crate) fn final_path(record: &Record) -> PathBuf {
    Path::new(&record.download.directory).join(&record.download.file_name)
}

/// Admission saves the canonical directory. A folder swapped for a symbolic
/// link while a job is queued must never redirect a later write or publication.
pub(crate) async fn check_directory(path: &Path) -> Result<()> {
    let dir = path.parent().ok_or(Error::InvalidDirectory)?;
    if !dir.is_absolute()
        || tokio::fs::canonicalize(dir)
            .await
            .map_err(|_| Error::InvalidDirectory)?
            != dir
    {
        return Err(Error::InvalidDirectory);
    }
    Ok(())
}

pub(crate) fn trash_path(record: &Record) -> Result<PathBuf> {
    let directory = if record.download.state == DownloadState::Completed {
        Path::new(&record.download.directory)
    } else {
        record
            .stage_directory
            .as_deref()
            .unwrap_or_else(|| Path::new(&record.download.directory))
    };
    if !directory.is_absolute() || directory.canonicalize()? != directory {
        return Err(Error::UnverifiedTrashFile);
    }
    if record.download.state == DownloadState::Completed {
        if !valid_file_name(&record.download.file_name) {
            return Err(Error::UnverifiedTrashFile);
        }
        Ok(final_path(record))
    } else {
        if !Uuid::parse_str(&record.download.id)
            .is_ok_and(|id| id.to_string() == record.download.id)
        {
            return Err(Error::UnverifiedTrashFile);
        }
        Ok(stage_path(record))
    }
}

pub(crate) fn open_regular_file(path: &Path) -> std::io::Result<fs::File> {
    open_existing_regular(path, false)
}

pub(crate) fn sync_received_file(path: &Path) -> std::io::Result<u64> {
    // Windows FlushFileBuffers needs a writable handle. Only request it for
    // this private delivery, never when reading a completed download.
    let file = open_existing_regular(path, cfg!(windows))?;
    file.sync_all()?;
    Ok(file.metadata()?.len())
}

fn open_existing_regular(path: &Path, writable: bool) -> std::io::Result<fs::File> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    Ok(file)
}

pub(crate) fn stage_is_published(record: &Record) -> bool {
    let stage = stage_path(record);
    let final_file = final_path(record);
    if record.ready_to_publish
        && fs::symlink_metadata(&stage)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        && record.publication_identity.is_some_and(|expected| {
            expected.length == record.download.bytes_written
                && read_publication_identity(&final_file)
                    .is_ok_and(|actual| expected.matches(actual))
        })
    {
        return true;
    }
    std::fs::symlink_metadata(&stage).is_ok_and(|metadata| metadata.file_type().is_file())
        && std::fs::symlink_metadata(&final_file)
            .is_ok_and(|metadata| metadata.file_type().is_file())
        && same_file::is_same_file(stage, final_file).unwrap_or(false)
}

#[cfg(unix)]
pub(crate) fn read_publication_identity(path: &Path) -> Result<PublicationIdentity> {
    use std::os::unix::fs::MetadataExt;
    use std::time::UNIX_EPOCH;

    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(Error::InvalidStage);
    }
    Ok(PublicationIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        length: metadata.len(),
        created: metadata
            .created()
            .ok()
            .and_then(|created| created.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| u64::try_from(duration.as_nanos()).ok()),
    })
}

/// NTFS otherwise zero-fills the gap up to each out-of-order write. A single
/// small write can then hold up a pause for minutes on a large download.
#[cfg(windows)]
pub(crate) fn set_sparse(file: &File, sparse: bool) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{
        Ioctl::{FILE_SET_SPARSE_BUFFER, FSCTL_SET_SPARSE},
        IO::DeviceIoControl,
    };

    let input = FILE_SET_SPARSE_BUFFER { SetSparse: sparse };
    let mut returned = 0;
    // SAFETY: the synchronous handle and both buffers live through the call.
    // Volumes without sparse support can still use ordinary file writes.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::from_ref(&input).cast(),
            std::mem::size_of_val(&input) as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(windows)]
pub(crate) fn read_publication_identity(path: &Path) -> Result<PublicationIdentity> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileAttributeTagInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };

    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The File keeps the handle alive and the structure is writable until the call returns.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(Error::InvalidStage);
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        const NAME_SURROGATE: u32 = 1 << 29;
        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        // Use the same non-following handle to distinguish links from tagged regular files.
        let read_tag = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileAttributeTagInfo,
                std::ptr::from_mut(&mut tag).cast(),
                std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if read_tag == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if tag.ReparseTag & NAME_SURROGATE != 0 {
            return Err(Error::InvalidStage);
        }
    }
    Ok(PublicationIdentity {
        device: info.dwVolumeSerialNumber.into(),
        inode: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        length: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        created: Some(
            (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
                | u64::from(info.ftCreationTime.dwLowDateTime),
        ),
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

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn sync_directory(directory: &Path) -> std::io::Result<()> {
    File::open(directory)?.sync_all()
}

// macOS: fsync on a folder does not reach the disk (only F_FULLFSYNC on files does), and opening
// Downloads to read it waits on a folder-access prompt even after files there were written.
#[cfg(not(all(unix, not(target_os = "macos"))))]
pub(crate) fn sync_directory(_directory: &Path) -> std::io::Result<()> {
    Ok(())
}

/// [`sync_directory`] on a blocking thread. Opening a folder can wait on an OS folder-access
/// prompt (macOS asks before an app reads Downloads), and that must not hold an async worker.
pub(crate) async fn sync_directory_async(directory: PathBuf) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || sync_directory(&directory))
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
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
                error_code: None,
                added_at_ms: None,
                completed_at_ms: None,
                segments: Vec::new(),
            },
            batch: None,
            queue_order: None,
            requested_connections: 1,
            connection_override: None,
            expected_length: None,
            expected_sha256: None,
            remote: None,
            validator: None,
            digests: Default::default(),
            sequential_source: None,
            preserve_on_resume: false,
            stage_directory: None,
            ready_to_publish: true,
            publication_identity: None,
            removal_pending: false,
            resume_on_open: false,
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
        assert!(records[0].download.added_at_ms.is_none());
        assert!(records[0].download.completed_at_ms.is_some());
        assert_eq!(fs::read(final_path(&records[0])).unwrap(), b"alpha");
    }

    #[test]
    fn container_checks_the_download_volume_before_writing() {
        let queue = tempfile::tempdir().unwrap();
        let files = tempfile::tempdir().unwrap();
        let (store, _) = Store::open_at(queue.path().to_owned(), Some(files.path())).unwrap();
        store.check_container_space(1).unwrap();
        assert!(matches!(
            store.check_container_space(u64::MAX),
            Err(Error::InsufficientSpace { .. })
        ));
    }

    #[test]
    fn mobile_upgrade_preserves_private_files_and_rebinds_new_files() {
        let queue = tempfile::tempdir().unwrap();
        let files = tempfile::tempdir().unwrap();
        let root = files.path().canonicalize().unwrap();
        let private = queue.path().canonicalize().unwrap().join("downloads");
        fs::create_dir(&private).unwrap();
        let (store, _) = Store::open(queue.path().to_owned()).unwrap();
        let mut old = journaled_file(&private);
        fs::rename(stage_path(&old), final_path(&old)).unwrap();
        old.download.directory = "/old/container/downloads".into();
        let mut recent = old.clone();
        recent.download.id = Uuid::new_v4().to_string();
        recent.download.mark_completed();
        recent.stage_directory = Some("/old/container/downloads".into());
        recent.download.directory = "/old/Documents/Data".into();
        store.save(&[old, recent]).unwrap();
        drop(store);
        let (_, records) = Store::load(
            queue.path().to_owned(),
            Some(&root),
            Some(root.clone()),
            None,
        )
        .unwrap();
        assert_eq!(records[0].download.state, DownloadState::Completed);
        assert_eq!(fs::read(final_path(&records[0])).unwrap(), b"alpha");
        assert!(records[0].stage_directory.is_none());
        assert_eq!(records[1].stage_directory.as_ref(), Some(&private));
        assert_eq!(final_path(&records[1]), root.join("Data/file.bin"));
        assert!(!root.join("Data").exists());
    }

    #[test]
    fn container_move_is_recovered_before_publication() {
        let queue = tempfile::tempdir().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let a = parent.path().join("old");
        let b = parent.path().join("new");
        fs::create_dir(&a).unwrap();
        let (store, _) = Store::open(queue.path().to_owned()).unwrap();
        let record = journaled_file(&a);
        store.save(std::slice::from_ref(&record)).unwrap();
        fs::rename(stage_path(&record), final_path(&record)).unwrap();
        fs::rename(a, &b).unwrap();
        drop(store);
        let (store, records) = Store::open_at(queue.path().to_owned(), Some(&b)).unwrap();
        assert_eq!(records[0].download.state, DownloadState::Completed);
        drop(store);
        let (_, records) = Store::open(queue.path().to_owned()).unwrap();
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
        assert!(records[0].download.completed_at_ms.is_none());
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
