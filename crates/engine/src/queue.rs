use crate::model::Record;
use crate::scheduler::{Conditions, Recovery};
use crate::store::Store;
use crate::{
    valid_file_name, Download, DownloadState, Error, QueueMove, Result, Segment, Settings,
};
use std::collections::{HashMap, HashSet};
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
    pub(super) settings: Settings,
    pub(super) default_connections: Option<usize>,
    pub(super) conditions: Option<Conditions>,
    pub(super) recovery: HashMap<String, Recovery>,
    pub(super) dispatch_suspended: bool,
    pub(super) dispatch_scope: Option<HashSet<String>>,
    /// Downloads that conditions stopped, with the order in which they had started.
    deferred: HashMap<String, u64>,
    claims: u64,
}

impl Queue {
    pub(super) fn new(records: Vec<Record>, settings: Settings) -> Self {
        let mut queue = Self {
            indices: HashMap::with_capacity(records.len()),
            records,
            running: HashMap::new(),
            settings,
            default_connections: None,
            conditions: None,
            recovery: HashMap::new(),
            dispatch_suspended: false,
            dispatch_scope: None,
            deferred: HashMap::new(),
            claims: 0,
        };
        queue.reindex();
        queue
    }

    pub(super) fn index(&self, id: &str) -> Result<usize> {
        let index = self.indices.get(id).copied().ok_or(Error::NotFound)?;
        if self.records[index].removal_pending {
            return Err(Error::Removing);
        }
        Ok(index)
    }

    pub(super) fn pending_removal_index(&self, id: &str) -> usize {
        let index = self.indices[id];
        debug_assert!(self.records[index].removal_pending);
        index
    }

    pub(super) fn records(&self) -> &[Record] {
        &self.records
    }

    pub(super) fn record_mut(&mut self, index: usize) -> &mut Record {
        &mut self.records[index]
    }

    fn is_waiting(&self, record: &Record) -> bool {
        record.download.state == DownloadState::Queued
            && !record.removal_pending
            && !self.running.contains_key(&record.download.id)
    }

    pub(super) fn waiting_indices(&self) -> Vec<usize> {
        let mut waiting: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .filter_map(|(index, record)| self.is_waiting(record).then_some(index))
            .collect();
        waiting.sort_unstable_by_key(|&index| (self.records[index].queue_order, index));
        waiting
    }

    pub(super) fn next_queue_order(&self) -> usize {
        self.records
            .iter()
            .filter_map(|record| record.queue_order)
            .max()
            .map_or(0, |last| last.saturating_add(1))
    }

    /// Make room ahead of the waiting downloads, except those that were stopped together
    /// with this one and had started before it.
    pub(super) fn deferred_order(&mut self, id: &str, claim: u64) -> usize {
        let waiting = self.waiting_indices();
        let place = waiting
            .iter()
            .take_while(|&&index| {
                self.deferred
                    .get(&self.records[index].download.id)
                    .is_some_and(|&earlier| earlier < claim)
            })
            .count();
        for (order, index) in waiting.into_iter().enumerate() {
            self.records[index].queue_order = Some(order + usize::from(order >= place));
        }
        self.deferred.insert(id.to_owned(), claim);
        place
    }

    pub(super) fn snapshots(&self) -> Vec<Download> {
        let mut waiting = self.waiting_indices().into_iter();
        self.records
            .iter()
            .enumerate()
            .filter(|(_, record)| !record.removal_pending)
            .map(|(index, record)| {
                let index = if self.is_waiting(record) {
                    waiting
                        .next()
                        .expect("sorted list contains each waiting record")
                } else {
                    index
                };
                self.snapshot(index)
            })
            .collect()
    }

    pub(super) fn move_waiting(
        &mut self,
        store: &Store,
        index: usize,
        to: QueueMove,
    ) -> Result<Vec<Download>> {
        let mut waiting = self.waiting_indices();
        let current = waiting
            .iter()
            .position(|&candidate| candidate == index)
            .ok_or_else(|| Error::InvalidState(self.snapshot(index).state))?;
        let destination = to.index(waiting.len())?;
        if current != destination {
            waiting.remove(current);
            waiting.insert(destination, index);
            self.deferred.remove(&self.records[index].download.id);
            let previous: Vec<_> = waiting
                .iter()
                .enumerate()
                .map(|(order, &index)| (index, self.records[index].queue_order.replace(order)))
                .collect();
            if let Err(error) = store.save(&self.records) {
                for (index, order) in previous {
                    self.records[index].queue_order = order;
                }
                return Err(error);
            }
        }
        Ok(waiting
            .into_iter()
            .map(|index| self.snapshot(index))
            .collect())
    }

    pub(super) fn active_run_count(&self) -> usize {
        self.running
            .values()
            .filter(|run| !run.verification)
            .count()
    }

    fn in_scope(&self, id: &str) -> bool {
        self.dispatch_scope
            .as_ref()
            .is_none_or(|scope| scope.contains(id))
    }

    pub(super) fn has_transfer_work(&self) -> bool {
        self.active_run_count() > 0
            || (!self.settings.queue_held
                && !self.dispatch_suspended
                && self.waiting_reason().is_none()
                && self
                    .records
                    .iter()
                    .any(|record| self.is_waiting(record) && self.in_scope(&record.download.id)))
    }

    pub(super) fn claim_waiting(&mut self) -> Vec<(String, Control)> {
        if self.settings.queue_held || self.dispatch_suspended || self.waiting_reason().is_some() {
            return Vec::new();
        }
        let available = self
            .settings
            .max_active
            .saturating_sub(self.active_run_count());
        if available == 0 {
            return Vec::new();
        }
        let now = tokio::time::Instant::now();
        let mut waiting = self.waiting_indices();
        waiting.retain(|&index| {
            let id = &self.records[index].download.id;
            self.in_scope(id)
                && self
                    .recovery
                    .get(id)
                    .is_none_or(|recovery| recovery.deadline <= now)
        });
        waiting
            .into_iter()
            .take(available)
            .map(|index| {
                let id = self.records[index].download.id.clone();
                let control = Control::new();
                let mut run = Run::new(control.clone());
                self.claims += 1;
                run.claim = self.claims;
                self.deferred.remove(&id);
                self.running.insert(id.clone(), run);
                (id, control)
            })
            .collect()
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

    pub(super) fn remove(&mut self, store: &Store, index: usize) -> Result<()> {
        let record = self.records.remove(index);
        if let Err(error) = store.save(&self.records) {
            self.records.insert(index, record);
            return Err(error);
        }
        self.reindex();
        Ok(())
    }

    fn reindex(&mut self) {
        self.indices.clear();
        for (index, record) in self.records.iter().enumerate() {
            self.indices
                .entry(record.download.id.clone())
                .or_insert(index);
        }
    }

    pub(super) fn completed_candidates(
        &self,
        size_bytes: u64,
        limit: usize,
    ) -> Vec<CompletedCandidate> {
        self.records
            .iter()
            .rev()
            .filter(|record| !record.removal_pending)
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
        if download.state == DownloadState::Queued
            && self
                .running
                .get(&download.id)
                .is_some_and(|run| !run.verification)
        {
            download.state = DownloadState::Preparing;
        }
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
            download.speed_bps = if run.checking_digest.is_none()
                && run.recent_start.elapsed() < Duration::from_secs(2)
            {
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
    pub(super) const DEFER: u8 = 3;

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
    pub(super) range_limit: Option<tokio::sync::watch::Sender<usize>>,
    pub(super) written: Vec<u64>,
    pub(super) received: u64,
    /// New bytes from this run. Unlike `received`, it leaves out what was already saved.
    pub(super) gained: u64,
    /// Counts up with every start, to keep the order when several stop at once.
    pub(super) claim: u64,
    recent_bytes: u64,
    recent_start: Instant,
    speed: u64,
    pub(super) active_streams: usize,
    pub(super) native: bool,
    /// The system delivered the whole file. Only its checks are left.
    pub(super) arrived: bool,
    pub(super) checking_digest: Option<Arc<std::sync::atomic::AtomicU64>>,
    verification: bool,
    /// This verification reads from the server, so download conditions apply to it.
    pub(super) uses_network: bool,
}

impl Run {
    pub(super) fn new(control: Control) -> Self {
        Self {
            control,
            range_limit: None,
            written: Vec::new(),
            received: 0,
            gained: 0,
            claim: 0,
            recent_bytes: 0,
            recent_start: Instant::now(),
            speed: 0,
            active_streams: 0,
            native: false,
            arrived: false,
            checking_digest: None,
            verification: false,
            uses_network: false,
        }
    }

    pub(super) fn for_verification(control: Control) -> Self {
        Self {
            verification: true,
            ..Self::new(control)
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
        self.gained += bytes;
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
            captured: false,
            expected_sha256: None,
            remote: None,
            validator: None,
            digests: Default::default(),
            sequential_source: None,
            preserve_on_resume: false,
            stage_directory: None,
            ready_to_publish: false,
            publication_identity: None,
            removal_pending: false,
            resume_on_open: false,
        }
    }

    #[test]
    fn completed_candidates_filter_before_taking_the_newest_matches() {
        use DownloadState::{Completed, Paused};

        let queue = Queue::new(
            vec![
                record("oldest", "oldest.bin", Completed, Some(12)),
                record("newest", "newest.bin", Completed, Some(12)),
                record("wrong-size", "wrong-size.bin", Completed, Some(13)),
                record("paused", "paused.bin", Paused, Some(12)),
                record("invalid-name", "../invalid.bin", Completed, Some(12)),
            ],
            Settings::default(),
        );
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
        let mut queue = Queue::new(
            vec![
                record("same", "first.bin", Completed, Some(12)),
                record("same", "second.bin", Completed, Some(13)),
            ],
            Settings::default(),
        );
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
        let rebuilt = Queue::new(reopened, Settings::default());
        assert_eq!(rebuilt.index("same").unwrap(), 0);
        assert_eq!(rebuilt.index("new").unwrap(), 2);
    }
}
