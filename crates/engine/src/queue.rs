use crate::model::Record;
use crate::store::Store;
use crate::{valid_file_name, Download, DownloadState, Error, Result, Segment};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedCandidate {
    pub id: String,
    pub directory: String,
    pub file_name: String,
}

pub(super) struct Queue {
    records: Vec<Record>,
    indices: HashMap<String, usize>,
    pub(super) running: HashMap<String, Run>,
}

impl Queue {
    pub(super) fn new(records: Vec<Record>) -> Self {
        let mut indices = HashMap::with_capacity(records.len());
        for (index, record) in records.iter().enumerate() {
            indices.entry(record.download.id.clone()).or_insert(index);
        }
        Self {
            records,
            indices,
            running: HashMap::new(),
        }
    }

    pub(super) fn index(&self, id: &str) -> Result<usize> {
        self.indices.get(id).copied().ok_or(Error::NotFound)
    }

    pub(super) fn records(&self) -> &[Record] {
        &self.records
    }

    pub(super) fn record_mut(&mut self, index: usize) -> &mut Record {
        &mut self.records[index]
    }

    pub(super) fn append(&mut self, store: &Store, record: Record) -> Result<()> {
        let index = self.records.len();
        self.records.push(record);
        if let Err(error) = store.save(&self.records) {
            self.records.pop();
            return Err(error);
        }
        self.indices
            .entry(self.records[index].download.id.clone())
            .or_insert(index);
        Ok(())
    }

    pub(super) fn completed_candidates(
        &self,
        size_bytes: u64,
        limit: usize,
    ) -> Vec<CompletedCandidate> {
        self.records
            .iter()
            .rev()
            .map(|record| &record.download)
            .filter(|download| {
                download.state == DownloadState::Completed
                    && download.total_bytes == Some(size_bytes)
                    && valid_file_name(&download.file_name)
            })
            .take(limit)
            .map(|download| CompletedCandidate {
                id: download.id.clone(),
                directory: download.directory.clone(),
                file_name: download.file_name.clone(),
            })
            .collect()
    }

    pub(super) fn snapshot(&self, index: usize) -> Download {
        let mut download = self.records[index].download.clone();
        if !matches!(
            download.state,
            DownloadState::Downloading | DownloadState::Pausing
        ) {
            return download;
        }
        if let Some(run) = self.running.get(&download.id) {
            download.bytes_written = run.received;
            for (segment, written) in download.segments.iter_mut().zip(&run.written) {
                segment.written = *written;
            }
            download.connections = run.active_streams;
            download.speed_bps = if run.recent_start.elapsed() < Duration::from_secs(2) {
                run.speed
            } else {
                0
            };
        }
        download
    }
}

#[derive(Clone)]
pub(super) struct Control {
    pub(super) stop: CancellationToken,
    action: Arc<AtomicU8>,
}

impl Control {
    pub(super) const PAUSE: u8 = 1;
    pub(super) const CANCEL: u8 = 2;

    pub(super) fn new() -> Self {
        Self {
            stop: CancellationToken::new(),
            action: Arc::new(AtomicU8::new(0)),
        }
    }

    pub(super) fn request(&self, action: u8) {
        self.action.store(action, Ordering::Release);
        self.stop.cancel();
    }

    pub(super) fn action(&self) -> u8 {
        self.action.load(Ordering::Acquire)
    }
}

pub(super) struct Run {
    pub(super) control: Control,
    pub(super) written: Vec<u64>,
    pub(super) received: u64,
    recent_bytes: u64,
    recent_start: Instant,
    speed: u64,
    pub(super) active_streams: usize,
}

impl Run {
    pub(super) fn new(control: Control) -> Self {
        Self {
            control,
            written: Vec::new(),
            received: 0,
            recent_bytes: 0,
            recent_start: Instant::now(),
            speed: 0,
            active_streams: 0,
        }
    }

    pub(super) fn reset_progress(&mut self, segments: &[Segment]) {
        self.written = segments.iter().map(|segment| segment.written).collect();
        self.received = self.written.iter().sum();
        self.recent_bytes = 0;
        self.recent_start = Instant::now();
        self.speed = 0;
    }

    pub(super) fn report(&mut self, segment: Option<usize>, bytes: u64) {
        if let Some(segment) = segment {
            self.written[segment] += bytes;
        }
        self.received += bytes;
        self.recent_bytes += bytes;
        let elapsed = self.recent_start.elapsed();
        if elapsed >= Duration::from_millis(350) {
            let rate = (self.recent_bytes as f64 / elapsed.as_secs_f64()) as u64;
            self.speed = if self.speed == 0 {
                rate
            } else {
                self.speed / 2 + rate / 2
            };
            self.recent_start = Instant::now();
            self.recent_bytes = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, file_name: &str, state: DownloadState, size: Option<u64>) -> Record {
        Record {
            download: Download {
                id: id.to_owned(),
                url: "https://example.com/file".into(),
                file_name: file_name.to_owned(),
                directory: "destination".into(),
                state,
                bytes_written: 0,
                total_bytes: size,
                speed_bps: 0,
                connections: 0,
                error: None,
                segments: Vec::new(),
            },
            requested_connections: 1,
            expected_length: None,
            remote: None,
            validator: None,
            ready_to_publish: false,
            publication_identity: None,
        }
    }

    #[test]
    fn completed_candidates_filter_before_taking_the_newest_matches() {
        use DownloadState::{Completed, Paused};

        let queue = Queue::new(vec![
            record("oldest", "oldest.bin", Completed, Some(12)),
            record("newest", "newest.bin", Completed, Some(12)),
            record("wrong-size", "wrong-size.bin", Completed, Some(13)),
            record("paused", "paused.bin", Paused, Some(12)),
            record("invalid-name", "../invalid.bin", Completed, Some(12)),
        ]);
        let candidates = queue.completed_candidates(12, 1);
        assert_eq!(
            candidates,
            vec![CompletedCandidate {
                id: "newest".into(),
                directory: "destination".into(),
                file_name: "newest.bin".into(),
            }]
        );
        assert_eq!(queue.completed_candidates(12, 2)[1].id, "oldest");
        assert!(queue.completed_candidates(12, 0).is_empty());
    }

    #[test]
    fn index_preserves_legacy_order_and_excludes_failed_appends() {
        use DownloadState::Completed;

        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(directory.path().to_owned()).unwrap();
        let mut queue = Queue::new(vec![
            record("same", "first.bin", Completed, Some(12)),
            record("same", "second.bin", Completed, Some(13)),
        ]);
        assert_eq!(
            queue.snapshot(queue.index("same").unwrap()).file_name,
            "first.bin"
        );

        let target = directory.path().join("queue.json");
        std::fs::create_dir(&target).unwrap();
        assert!(queue
            .append(&store, record("new", "new.bin", Completed, None))
            .is_err());
        assert!(matches!(queue.index("new"), Err(Error::NotFound)));
        assert_eq!(queue.records().len(), 2);

        std::fs::remove_dir(target).unwrap();
        queue
            .append(&store, record("new", "new.bin", Completed, None))
            .unwrap();
        assert_eq!(queue.index("new").unwrap(), 2);
        drop(store);

        let (_, reopened) = Store::open(directory.path().to_owned()).unwrap();
        let rebuilt = Queue::new(reopened);
        assert_eq!(rebuilt.index("same").unwrap(), 0);
        assert_eq!(rebuilt.index("new").unwrap(), 2);
    }
}
