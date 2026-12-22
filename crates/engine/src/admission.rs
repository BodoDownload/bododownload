//! Validate an incoming request, select a destination and commit it to the queue.

use crate::model::{now_ms, Record, RemoteAdmission};
use crate::{
    file_folder, folders, handoff, http, parse_url, valid_file_name, AddRequest, Download,
    DownloadState, Engine, Error, LinkProbe, Result, DEFAULT_CONNECTIONS, MAX_CONNECTIONS,
    MAX_NAME_BYTES,
};
use reqwest::Url;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::time::Duration;
use tokio::runtime::Handle;
use uuid::Uuid;

#[derive(Default)]
struct Import<'a> {
    batch: Option<&'a str>,
    allow_copy: bool,
    explicit_directory: bool,
    naming: Option<Naming>,
    expected_sha256: Option<[u8; 32]>,
    captured: bool,
}

impl Engine {
    /// Inspect the response headers without starting a download or writing to disk.
    pub async fn probe_size(&self, url: &str) -> Result<Option<u64>> {
        let url = parse_url(url)?;
        Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        tokio::time::timeout(Duration::from_secs(10), http::probe_size(self, &url))
            .await
            .map_err(|_| Error::Timeout)?
    }

    /// Inspect an HTTP link without adding a transfer or writing to disk.
    pub async fn probe_link(&self, url: &str) -> Result<LinkProbe> {
        let url = parse_url(url)?;
        Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        tokio::time::timeout(Duration::from_secs(10), http::probe_link(self, &url))
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub async fn add(&self, request: AddRequest) -> Result<Download> {
        self.add_with_expected_length(request, None).await
    }

    /// Accept a requested output path exactly or fail. Inferred names keep
    /// normal collision handling. Persist an optional checksum before dispatch.
    pub async fn add_file(
        &self,
        request: AddRequest,
        expected_sha256: Option<[u8; 32]>,
    ) -> Result<Download> {
        let import = Import {
            allow_copy: true,
            naming: Some(if request.file_name.is_some() {
                Naming::Exact
            } else {
                Naming::Reuse
            }),
            expected_sha256,
            ..Import::default()
        };
        self.add_request(request, None, None, None, Some(import))
            .await
    }

    /// The stopped or failed download that an earlier `add_file` with this request left
    /// behind. Continuing it avoids a second row with a partial file of its own.
    pub fn unfinished(
        &self,
        request: &AddRequest,
        expected_sha256: Option<[u8; 32]>,
    ) -> Option<Download> {
        let url = parse_url(&request.url).ok()?;
        let directory = Path::new(&request.directory);
        let organized = self.inner.store.organized.as_deref() == Some(directory);
        let queue = self.queue();
        let record = queue.records().iter().rev().find(|record| {
            let saved = Path::new(&record.download.directory);
            matches!(
                record.download.state,
                DownloadState::Paused | DownloadState::Failed
            ) && record.matches_link(url.as_str())
                && record.remote.is_none()
                && record.expected_sha256 == expected_sha256
                && !queue.running.contains_key(&record.download.id)
                && (saved == directory || (organized && saved.parent() == Some(directory)))
                && request
                    .file_name
                    .as_ref()
                    .is_none_or(|name| *name == record.download.file_name)
        })?;
        Some(record.download.clone())
    }

    pub async fn add_with_expected_length(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
    ) -> Result<Download> {
        self.add_request(request, expected_length, None, None, None)
            .await
    }

    /// User-initiated imports check again under the admission lock. A second
    /// window or an overlapping paste can arrive after the UI's initial check.
    pub async fn import(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        batch: Option<&str>,
        allow_copy: bool,
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                batch,
                allow_copy,
                explicit_directory: false,
                ..Import::default()
            }),
        )
        .await
    }

    /// Preserve the desktop picker destination, even when it is the default
    /// download root. Mobile containers must still use a managed category.
    pub async fn import_to_directory(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        batch: Option<&str>,
        allow_copy: bool,
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                batch,
                allow_copy,
                explicit_directory: true,
                ..Import::default()
            }),
        )
        .await
    }

    /// Single-file form, including browser offers. Keep normal import naming
    /// and duplicate checks while committing the user's digest before dispatch.
    pub async fn import_verified(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        explicit_directory: bool,
        allow_copy: bool,
        digest: [u8; 32],
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                allow_copy,
                explicit_directory,
                expected_sha256: Some(digest),
                ..Import::default()
            }),
        )
        .await
    }

    /// A download the browser has paused and still holds. Fail instead of saving a web page
    /// in place of the file, so that the browser can continue its own copy.
    pub async fn import_captured(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        explicit_directory: bool,
        allow_copy: bool,
    ) -> Result<Download> {
        self.add_request(
            request,
            expected_length,
            None,
            None,
            Some(Import {
                allow_copy,
                explicit_directory,
                captured: true,
                ..Import::default()
            }),
        )
        .await
    }

    pub fn existing(&self, link: &str) -> Option<Download> {
        let url = parse_url(link).ok()?;
        let queue = self.queue();
        queue
            .records()
            .iter()
            .rev()
            .find(|r| r.matches_link(url.as_str()))
            .map(|r| r.download.clone())
    }

    /// Match one paste against one queue snapshot. Keep the latest copy of
    /// each matching link, even when a previous download used a different name.
    pub fn existing_links(&self, links: &[Url]) -> HashMap<String, Download> {
        let wanted = links
            .iter()
            .map(Url::as_str)
            .collect::<std::collections::HashSet<_>>();
        let queue = self.queue();
        let mut matches = HashMap::new();
        for record in queue.records().iter().rev() {
            let url = record.download.url.as_str();
            if !record.removal_pending
                && record.download.state != DownloadState::Canceled
                && wanted.contains(url)
            {
                matches
                    .entry(url.to_owned())
                    .or_insert_with(|| record.download.clone());
                if matches.len() == wanted.len() {
                    break;
                }
            }
        }
        matches
    }

    pub fn batch_members(&self, id: &str) -> Vec<String> {
        let queue = self.queue();
        let Some(batch) = queue
            .index(id)
            .ok()
            .and_then(|i| queue.records()[i].batch.as_ref())
        else {
            return Vec::new();
        };
        queue
            .records()
            .iter()
            .filter(|r| r.batch.as_ref() == Some(batch) && !r.removal_pending)
            .map(|r| r.download.id.clone())
            .collect()
    }

    pub async fn add_remote(
        &self,
        request: AddRequest,
        expected_length: u64,
        reserve_bytes: u64,
        peer_id: &str,
        request_id: &str,
    ) -> Result<Download> {
        self.add_remote_seed(
            request,
            expected_length,
            reserve_bytes,
            peer_id,
            request_id,
            None,
        )
        .await
    }

    pub(super) async fn add_remote_seed(
        &self,
        request: AddRequest,
        expected_length: u64,
        reserve_bytes: u64,
        peer_id: &str,
        request_id: &str,
        seed: Option<handoff::Seed>,
    ) -> Result<Download> {
        if expected_length == 0 || expected_length > i64::MAX as u64 {
            return Err(Error::InvalidExpectedLength);
        }
        if [peer_id, request_id].iter().any(|value| {
            value.is_empty()
                || value.len() > 128
                || !value.bytes().all(|byte| byte.is_ascii_graphic())
        }) {
            return Err(Error::InvalidRemoteIdentity);
        }
        let remote = RemoteAdmission {
            peer_id: peer_id.to_owned(),
            request_id: request_id.to_owned(),
            organized: None,
            file_name: request
                .file_name
                .as_deref()
                .map(str::trim)
                .map(str::to_owned),
            reserve_bytes,
            entity: None,
        };
        self.add_request(request, Some(expected_length), Some(remote), seed, None)
            .await
    }

    async fn add_request(
        &self,
        request: AddRequest,
        expected_length: Option<u64>,
        mut remote: Option<RemoteAdmission>,
        seed: Option<handoff::Seed>,
        import: Option<Import<'_>>,
    ) -> Result<Download> {
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        let url = parse_url(&request.url)?;
        if request.directory.trim().is_empty() {
            return Err(Error::InvalidDirectory);
        }
        let directory = tokio::fs::canonicalize(request.directory)
            .await
            .map_err(|_| Error::InvalidDirectory)?;
        if !tokio::fs::metadata(&directory).await?.is_dir() {
            return Err(Error::InvalidDirectory);
        }
        let name = match request.file_name.as_deref().map(str::trim) {
            Some(name) if valid_file_name(name) => name.to_owned(),
            Some(_) => return Err(Error::InvalidFileName),
            None => http::filename::from_url(&url),
        };
        let organized = self.inner.store.organized.as_ref() == Some(&directory)
            && !import.as_ref().is_some_and(|i| i.explicit_directory);
        if !organized && self.inner.store.private_stages.is_some() {
            return Err(Error::InvalidDirectory);
        }
        if let Some(admission) = &mut remote {
            admission.organized = Some(organized);
        }
        let requested_connections = request
            .connections
            .unwrap_or(DEFAULT_CONNECTIONS)
            .clamp(1, MAX_CONNECTIONS);
        let id = Uuid::new_v4().to_string();
        let download = {
            let mut queue = self.queue();
            if import.as_ref().is_some_and(|i| !i.allow_copy)
                && queue.records().iter().any(|r| r.matches_link(url.as_str()))
            {
                return Err(Error::Duplicate);
            }
            if let Some(remote) = &remote {
                if let Some((record, existing)) = queue.records().iter().find_map(|record| {
                    let existing = record.remote.as_ref()?;
                    (existing.peer_id == remote.peer_id && existing.request_id == remote.request_id)
                        .then_some((record, existing))
                }) {
                    // Replays never reclassify an existing file or create a
                    // folder. Older journals stored the resolved path but no
                    // routing flag, including custom and retired categories.
                    let assigned = Path::new(&record.download.directory);
                    let same_destination = match (existing.organized, organized) {
                        (Some(true) | None, true) => {
                            assigned.parent() == Some(directory.as_path())
                                && assigned
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(folders::valid_folder)
                        }
                        (Some(false) | None, false) => assigned == directory,
                        _ => false,
                    };
                    if record.download.url != url.as_str()
                        || !same_destination
                        || record.expected_length != expected_length
                        || record.requested_connections != requested_connections
                        || existing.file_name != remote.file_name
                    {
                        return Err(Error::RemoteRequestConflict);
                    }
                    return Ok(queue.snapshot(queue.index(&record.download.id)?));
                }
            }
            let directory = if organized {
                folders::child(&directory, file_folder(&name))?
            } else {
                directory
            };
            let directory_label = directory
                .to_str()
                .ok_or(Error::InvalidDirectory)?
                .to_owned();
            if let Some(remote) = &remote {
                let available =
                    self.remote_space(&queue, &directory, remote.reserve_bytes, None)?;
                // Imported ranges are already allocated on this volume.
                let length = expected_length.expect("remote downloads have a length");
                let required = length
                    .saturating_sub(seed.as_ref().map_or(0, handoff::Seed::allocated))
                    .saturating_add(self.inner.store.publishing_copy(length));
                if required > available {
                    return Err(Error::InsufficientSpace {
                        required,
                        available,
                    });
                }
            }
            if remote.is_none() && self.inner.store.private_stages.is_none() {
                if let Some(required) = expected_length {
                    self.check_local_space(&queue, &directory, &id, required)?;
                }
            }
            let naming = import
                .as_ref()
                .and_then(|i| i.naming)
                .unwrap_or(Naming::Distinct);
            let file_name =
                available_name(&name, &directory, &directory_label, queue.records(), naming)?;
            let download = Download {
                id: id.clone(),
                url: url.into(),
                file_name,
                directory: directory_label,
                state: DownloadState::Queued,
                bytes_written: 0,
                total_bytes: if remote.is_some() {
                    expected_length
                } else {
                    None
                },
                speed_bps: 0,
                connections: 0,
                error: None,
                error_code: None,
                added_at_ms: now_ms(),
                completed_at_ms: None,
                segments: Vec::new(),
            };
            let order = queue.next_queue_order();
            let mut record = Record {
                download,
                stage_directory: self.inner.store.private_stages.clone(),
                expected_sha256: import.as_ref().and_then(|i| i.expected_sha256),
                captured: import.as_ref().is_some_and(|i| i.captured),
                batch: import.and_then(|i| i.batch.map(String::from)),
                queue_order: Some(order),
                requested_connections,
                connection_override: request.connections.map(|_| requested_connections),
                expected_length,
                remote,
                validator: None,
                digests: Default::default(),
                sequential_source: None,
                preserve_on_resume: false,
                ready_to_publish: false,
                publication_identity: None,
                removal_pending: false,
                resume_on_open: false,
            };
            let imported = seed.map(|seed| seed.install(&mut record)).transpose()?;
            let download = record.download.clone();
            if let Err(error) = queue.append(&self.inner.store, record) {
                if let Some(path) = imported {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
            download
        };
        self.dispatch(&runtime);
        Ok(download)
    }
}

/// Which rows still hold a name whose file is not in the folder. `Exact` accepts just the
/// requested name. `Reuse` can add a number, but ignores rows that are finished or failed.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Naming {
    Distinct,
    Reuse,
    Exact,
}

pub(super) fn available_name(
    name: &str,
    directory: &Path,
    directory_label: &str,
    records: &[Record],
    naming: Naming,
) -> Result<String> {
    let exact = naming == Naming::Exact;
    let (stem, extension) = folders::split_name(name);
    let attempts = if exact { 1 } else { 10_000 };
    for attempt in 0..attempts {
        let candidate = if attempt == 0 {
            name.to_owned()
        } else {
            let suffix = format!(" ({attempt})");
            let budget = MAX_NAME_BYTES - suffix.len();
            let end = stem.floor_char_boundary(budget.saturating_sub(extension.len()));
            if end == 0 {
                // With an exceptionally long extension, keep the suffix
                // visible and never slice through a UTF-8 character.
                format!("{}{suffix}", &name[..name.floor_char_boundary(budget)])
            } else {
                format!("{}{suffix}{extension}", &stem[..end])
            }
        };
        if records.iter().any(|record| {
            record.download.directory == directory_label
                && record.download.file_name.eq_ignore_ascii_case(&candidate)
                && record.download.state != DownloadState::Canceled
                // A path is reusable after its completed file has moved away or its
                // download has failed. The filesystem and pending jobs still take precedence.
                && !(naming != Naming::Distinct
                    && matches!(
                        record.download.state,
                        DownloadState::Completed | DownloadState::Failed
                    ))
        }) {
            if exact {
                return Err(Error::NameReserved);
            }
            continue;
        }
        match std::fs::symlink_metadata(directory.join(&candidate)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error.into()),
            Ok(_) => continue,
        }
    }
    Err(Error::NameCollision)
}
