use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    pub url: String,
    pub directory: String,
    pub file_name: Option<String>,
    pub connections: Option<usize>,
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
    pub segments: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Validator {
    pub(crate) resource: String,
    pub(crate) etag: String,
    pub(crate) length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) download: Download,
    pub(crate) requested_connections: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) remote: Option<RemoteAdmission>,
    pub(crate) validator: Option<Validator>,
    pub(crate) ready_to_publish: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publication_identity: Option<PublicationIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RemoteAdmission {
    pub(crate) peer_id: String,
    pub(crate) request_id: String,
    pub(crate) file_name: Option<String>,
    pub(crate) reserve_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PublicationIdentity {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    pub(crate) length: u64,
}

pub(crate) fn segments_for(length: u64, requested: usize) -> Vec<Segment> {
    const MIN_RANGE: u64 = 4 * 1024 * 1024;

    if length == 0 {
        return Vec::new();
    }
    let count = requested.min(length.div_ceil(MIN_RANGE) as usize).max(1) as u64;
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
