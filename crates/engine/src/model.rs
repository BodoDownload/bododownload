use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const MIN_RANGE_BYTES: u64 = 4 * 1024 * 1024;
const MIN_TAIL_BYTES: u64 = 8 * 1024 * 1024;
/// Enough for a 64-connection download to keep splitting its slowest tails near the end.
pub(crate) const MAX_STORED_SEGMENTS: usize = 256;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    pub url: String,
    pub directory: String,
    pub file_name: Option<String>,
    pub connections: Option<usize>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkProbe {
    pub file_name: String,
    pub total_bytes: Option<u64>,
    pub resumable: bool,
    pub final_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    Queued,
    Preparing,
    Downloading,
    Pausing,
    Paused,
    Finalizing,
    Completed,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub written: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadErrorCode {
    LinkRefreshRequired,
    /// A live browser offer must not resume this file without checking it.
    IntegrityFailure,
}

impl DownloadErrorCode {
    // The decision is only needed during admission. Keep the readable error
    // on disk without writing a new enum value unknown to older clients.
    fn transient(code: &Option<Self>) -> bool {
        matches!(code, Some(Self::IntegrityFailure))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub id: String,
    pub url: String,
    pub file_name: String,
    pub directory: String,
    pub state: DownloadState,
    pub bytes_written: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub connections: usize,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "DownloadErrorCode::transient")]
    pub error_code: Option<DownloadErrorCode>,
    #[serde(default)]
    pub added_at_ms: Option<u64>,
    #[serde(default)]
    pub completed_at_ms: Option<u64>,
    pub segments: Vec<Segment>,
}

impl Download {
    pub(crate) fn mark_completed(&mut self) {
        self.state = DownloadState::Completed;
        self.completed_at_ms = now_ms();
        self.error = None;
        self.error_code = None;
    }
}

pub(crate) fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Validator {
    pub(crate) resource: String,
    pub(crate) etag: String,
    pub(crate) length: u64,
}

impl Validator {
    /// Many hosts redirect every request to a freshly signed address. The same site and path
    /// with the same strong entity tag and length is the same file, whatever the query says.
    pub(crate) fn same_entity(&self, other: &Self) -> bool {
        self.etag == other.etag
            && self.length == other.length
            && (self.resource == other.resource
                || matches!(
                    (
                        reqwest::Url::parse(&self.resource),
                        reqwest::Url::parse(&other.resource),
                    ),
                    (Ok(a), Ok(b)) if a.origin() == b.origin() && a.path() == b.path()
                ))
    }
}

/// A sequential body can have a strong entity tag without allowing range
/// requests. Its checksum may carry forward, but its offsets may never do so.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct ChecksumSource {
    pub(crate) resource: String,
    pub(crate) etag: String,
}

impl ChecksumSource {
    pub(crate) fn key<'a>(
        ranges: Option<&'a Validator>,
        sequential: Option<&'a Self>,
    ) -> Option<(&'a str, &'a str)> {
        ranges
            .map(|v| (v.resource.as_str(), v.etag.as_str()))
            .or_else(|| sequential.map(|v| (v.resource.as_str(), v.etag.as_str())))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) download: Download,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) batch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) queue_order: Option<usize>,
    /// Files visible to other apps must never contain partial transfers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage_directory: Option<std::path::PathBuf>,
    pub(crate) requested_connections: usize,
    /// Keep the original request intact for paired-device replay checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) connection_override: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_length: Option<u64>,
    /// Taken over from a browser that still has its own copy of the download.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) captured: bool,
    /// User-provided digest, independent of validators and server-supplied
    /// checksums, including after a retry or a process restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_sha256: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) remote: Option<RemoteAdmission>,
    pub(crate) validator: Option<Validator>,
    #[serde(default, skip_serializing_if = "crate::integrity::Digests::is_empty")]
    pub(crate) digests: crate::integrity::Digests,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sequential_source: Option<ChecksumSource>,
    #[serde(default)]
    pub(crate) preserve_on_resume: bool,
    pub(crate) ready_to_publish: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publication_identity: Option<PublicationIdentity>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) removal_pending: bool,
    /// Set when quitting the app paused a running download, so the next launch continues it
    /// ahead of the downloads that were only waiting. A user pause clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) resume_on_open: bool,
}

impl Record {
    pub(crate) fn connection_limit(&self, default: Option<usize>) -> usize {
        self.connection_override
            .or(default)
            .unwrap_or(self.requested_connections)
            .clamp(1, crate::MAX_CONNECTIONS)
    }

    pub(crate) fn matches_link(&self, url: &str) -> bool {
        !self.removal_pending
            && self.download.state != DownloadState::Canceled
            && self.download.url == url
    }

    /// The browser's cookies stay in the browser, so a site can answer a captured link with
    /// its sign-in page. Only a page that was offered as one, or a body with exactly the size
    /// that the browser saw, is the file.
    pub(crate) fn refuses_page(&self, length: Option<u64>) -> bool {
        let page = std::path::Path::new(&self.download.file_name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                ["html", "htm", "xhtml", "mht", "mhtml"]
                    .iter()
                    .any(|page| extension.eq_ignore_ascii_case(page))
            });
        self.captured && !page && (length.is_none() || length != self.expected_length)
    }

    pub(crate) fn can_restart_source(&self) -> bool {
        self.remote.is_none()
            && !self.ready_to_publish
            && self.publication_identity.is_none()
            && !self.preserve_on_resume
            && self.download.bytes_written == 0
            && self
                .download
                .segments
                .iter()
                .all(|segment| segment.written == 0)
    }

    pub(crate) fn can_refresh_source(&self) -> bool {
        self.can_restart_source()
            || (self.can_replace_source() && crate::http::has_reusable_stage(self))
    }

    pub(crate) fn requeue(&mut self, order: usize) {
        self.download.state = DownloadState::Queued;
        self.download.error = None;
        self.download.error_code = None;
        self.queue_order = Some(order);
        self.resume_on_open = false;
    }

    pub(crate) fn can_relocate(&self) -> bool {
        self.remote.is_none()
            && self.stage_directory.is_none()
            && matches!(
                self.download.state,
                DownloadState::Paused | DownloadState::Failed
            )
    }

    pub(crate) fn can_replace_source(&self) -> bool {
        self.remote.is_none()
            && !self.ready_to_publish
            && self.validator.is_some()
            && self.download.bytes_written > 0
    }

    /// A stopped download without a strong validator starts again from zero, so its partial
    /// file only takes space. A fully received one waiting to publish keeps its file.
    pub(crate) fn has_dead_stage(&self) -> bool {
        self.validator.is_none()
            && !self.ready_to_publish
            && !self.removal_pending
            && matches!(
                self.download.state,
                crate::DownloadState::Paused | crate::DownloadState::Failed
            )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RemoteAdmission {
    pub(crate) peer_id: String,
    pub(crate) request_id: String,
    /// Distinguish a request for the default destination from an explicit
    /// directory which happened to be one of its children.
    /// Missing on queues written before URL filenames were decoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) organized: Option<bool>,
    pub(crate) file_name: Option<String>,
    pub(crate) reserve_bytes: u64,
    /// The file a device sent. The validator can get a newly signed address later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) entity: Option<[u8; 32]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PublicationIdentity {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) length: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) created: Option<u64>,
}

impl PublicationIdentity {
    /// The system can number a volume differently each time it mounts, so an external
    /// drive that was plugged in again only matches by its files. Rely on the volume
    /// number just for records without a creation time.
    ///
    /// Linux also renumbers the files on FAT and exFAT drives. Nothing there can set a
    /// creation time, so that time and the length are enough.
    pub(crate) fn matches(self, file: Self) -> bool {
        self.length == file.length
            && match self.created {
                Some(created) => {
                    file.created == Some(created)
                        && (cfg!(target_os = "linux") || self.inode == file.inode)
                }
                None => self.device == file.device && self.inode == file.inode,
            }
    }
}

pub(crate) fn segments_for(length: u64, requested: usize) -> Vec<Segment> {
    if length == 0 {
        return Vec::new();
    }
    let count = (requested as u64)
        .min(length.div_ceil(MIN_RANGE_BYTES))
        .max(1);
    let base = length / count;
    let extra = length % count;
    let mut start = 0;

    (0..count)
        .map(|index| {
            let end = start + base + u64::from(index < extra);
            let segment = Segment {
                start,
                end,
                written: 0,
            };
            start = end;
            segment
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    IdleWorkers,
    ConnectionLimit,
}

pub(crate) fn tail_split_counts(
    segments: &[Segment],
    written: &[u64],
    limit: usize,
    reason: Split,
) -> Vec<usize> {
    let remaining: Vec<_> = segments
        .iter()
        .zip(written)
        .map(|(segment, bytes)| (segment.end - segment.start).saturating_sub(*bytes))
        .collect();
    let mut parts: Vec<_> = remaining
        .iter()
        .map(|bytes| usize::from(*bytes > 0))
        .collect();
    let unfinished = parts.iter().sum::<usize>();
    if segments.len().saturating_add(limit) > MAX_STORED_SEGMENTS || unfinished >= limit {
        return parts;
    }

    // Avoid interrupting short tails just to fill idle slots. A requested limit
    // change already stopped the old writers, so only the normal size floor applies.
    let divisor = if unfinished > 1 { 2 } else { 4 };
    for _ in unfinished..limit {
        let largest = (0..remaining.len())
            .filter(|&index| {
                let size = segments[index].end - segments[index].start;
                (reason == Split::ConnectionLimit
                    || remaining[index] >= MIN_TAIL_BYTES.max(size.div_ceil(divisor)))
                    && (parts[index] as u64) < remaining[index].div_ceil(MIN_RANGE_BYTES)
            })
            .max_by_key(|&index| remaining[index].div_ceil(parts[index] as u64));
        let Some(index) = largest else { break };
        parts[index] += 1;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn a_drive_that_was_plugged_in_again_still_has_its_files() {
        let saved = PublicationIdentity {
            device: 1,
            inode: 2,
            length: 3,
            created: Some(4),
        };
        assert!(saved.matches(PublicationIdentity { device: 9, ..saved }));
        let renumbered = PublicationIdentity { inode: 9, ..saved };
        assert_eq!(saved.matches(renumbered), cfg!(target_os = "linux"));
        let replaced = PublicationIdentity {
            created: Some(9),
            ..saved
        };
        assert!(!saved.matches(replaced));
        let untimed = PublicationIdentity {
            created: None,
            ..saved
        };
        assert!(!untimed.matches(PublicationIdentity {
            inode: 9,
            ..untimed
        }));
    }

    #[test]
    fn legacy_completed_download_has_no_fabricated_dates() {
        let download: Download = serde_json::from_value(serde_json::json!({
            "id": "legacy",
            "url": "https://example.com/legacy.bin",
            "fileName": "legacy.bin",
            "directory": "downloads",
            "state": "completed",
            "bytesWritten": 100,
            "totalBytes": 100,
            "speedBps": 0,
            "connections": 0,
            "error": null,
            "segments": []
        }))
        .unwrap();
        let serialized = serde_json::to_value(download).unwrap();
        assert_eq!(serialized.get("addedAtMs"), Some(&serde_json::Value::Null));
        assert_eq!(
            serialized.get("completedAtMs"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(serialized.get("errorCode"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn tail_split_uses_idle_slots_to_divide_two_large_ranges() {
        let segments = segments_for(64 * MIB, 4);
        let written = [4 * MIB, 0, 16 * MIB, 16 * MIB];
        assert_eq!(
            tail_split_counts(&segments, &written, 4, Split::IdleWorkers),
            [2, 2, 0, 0]
        );
    }

    #[test]
    fn tail_split_keeps_short_ranges_on_one_stream() {
        let segments = segments_for(64 * MIB, 4);
        let written = [0, 10 * MIB, 16 * MIB, 16 * MIB];
        assert_eq!(
            tail_split_counts(&segments, &written, 4, Split::IdleWorkers),
            [3, 1, 0, 0]
        );
        let written = [10 * MIB, 10 * MIB, 16 * MIB, 16 * MIB];
        assert_eq!(
            tail_split_counts(&segments, &written, 4, Split::IdleWorkers),
            [1, 1, 0, 0]
        );
        assert_eq!(
            tail_split_counts(&segments, &written, 4, Split::ConnectionLimit),
            [2, 2, 0, 0]
        );
    }

    #[test]
    fn tail_split_respects_the_persisted_segment_budget() {
        let mut written = [8 * MIB; MAX_STORED_SEGMENTS];
        written[0] = 0;
        let segments = segments_for(8 * MIB * MAX_STORED_SEGMENTS as u64, MAX_STORED_SEGMENTS);
        let mut expected = [0; MAX_STORED_SEGMENTS];
        expected[0] = 1;
        assert_eq!(
            tail_split_counts(&segments, &written, 8, Split::IdleWorkers),
            expected
        );
    }
}
