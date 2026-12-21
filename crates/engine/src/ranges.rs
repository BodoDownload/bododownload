//! Split work across connections and checkpoint only durable progress.

use crate::model::{segments_for, tail_split_counts, Record};
use crate::{DownloadState, Engine, Error, Result, Segment};
use tokio_util::sync::CancellationToken;

impl Engine {
    pub(super) fn outlying_range(&self, id: &str) -> Result<Option<usize>> {
        const MIN_PEER_BYTES: u64 = 6 * 1024 * 1024;
        const MIN_BYTES_TO_RESTART: u64 = 8 * 1024 * 1024;

        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        if run.active_streams != record.download.segments.len() {
            return Ok(None);
        }

        let Some((index, slowest)) = run
            .written
            .iter()
            .copied()
            .enumerate()
            .min_by_key(|(_, bytes)| *bytes)
        else {
            return Ok(None);
        };
        let segment = &record.download.segments[index];
        let remaining = (segment.end - segment.start).saturating_sub(slowest);
        let healthy_peers = run
            .written
            .iter()
            .copied()
            .enumerate()
            .all(|(peer, bytes)| {
                peer == index || bytes >= MIN_PEER_BYTES.max(slowest.saturating_mul(4))
            });
        Ok((healthy_peers && remaining >= MIN_BYTES_TO_RESTART).then_some(index))
    }

    pub(super) fn lagging_tail(
        &self,
        id: &str,
        can_switch_sessions: bool,
    ) -> Result<Option<usize>> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        if run.active_streams != 1 || queue.settings.speed_limit_bytes_per_second.is_some() {
            return Ok(None);
        }
        let mut unfinished = record
            .download
            .segments
            .iter()
            .zip(&run.written)
            .enumerate()
            .filter(|(_, (segment, written))| **written < segment.end - segment.start);
        let Some((index, (segment, &written))) = unfinished.next() else {
            return Ok(None);
        };
        let size = segment.end - segment.start;
        let remaining = size - written;
        Ok((unfinished.next().is_none()
            && remaining >= 2 * 1024 * 1024
            && (can_switch_sessions || written <= size / 2))
            .then_some(index))
    }

    pub(super) fn can_redistribute_tails(&self, id: &str, allow_multiple: bool) -> Result<bool> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        let parts = tail_split_counts(
            &record.download.segments,
            &run.written,
            record.requested_connections,
        );
        Ok(
            (allow_multiple || parts.iter().filter(|&&count| count > 0).count() == 1)
                && parts.iter().any(|&count| count > 1),
        )
    }

    pub(super) fn redistribute_tails(&self, id: &str, stop: &CancellationToken) -> Result<Record> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        if stop.is_cancelled() {
            return Err(Error::Stopped);
        }

        let record = &queue.records()[index];
        let written: Vec<_> = record
            .download
            .segments
            .iter()
            .map(|segment| segment.written)
            .collect();
        let parts = tail_split_counts(
            &record.download.segments,
            &written,
            record.requested_connections,
        );
        if parts.iter().all(|&count| count <= 1) {
            return Ok(record.clone());
        }
        let mut replacement = Vec::with_capacity(record.download.segments.len());
        for (tail, count) in record.download.segments.iter().zip(parts) {
            if count <= 1 {
                replacement.push(tail.clone());
                continue;
            }

            let prefix_end = tail.start + tail.written;
            if tail.written > 0 {
                replacement.push(Segment {
                    start: tail.start,
                    end: prefix_end,
                    written: tail.written,
                });
            }
            replacement.extend(segments_for(tail.end - prefix_end, count).into_iter().map(
                |part| Segment {
                    start: prefix_end + part.start,
                    end: prefix_end + part.end,
                    written: 0,
                },
            ));
        }

        self.update(&mut queue, index, |record| {
            record.download.segments = replacement;
        })?;
        let updated = queue.records()[index].clone();
        queue
            .running
            .get_mut(id)
            .expect("active run")
            .reset_progress(&updated.download.segments);
        Ok(updated)
    }

    pub(super) fn report(&self, id: &str, segment: Option<usize>, bytes: u64) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.report(segment, bytes);
        }
    }

    pub(super) fn stream_started(&self, id: &str) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.active_streams += 1;
        }
    }

    pub(super) fn stream_stopped(&self, id: &str) {
        if let Some(run) = self.queue().running.get_mut(id) {
            run.active_streams = run.active_streams.saturating_sub(1);
        }
    }

    pub(super) fn uncheckpointed_offsets(&self, id: &str) -> Result<Option<Vec<u64>>> {
        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        let advanced = record
            .download
            .segments
            .iter()
            .zip(&run.written)
            .any(|(segment, offset)| segment.written != *offset);
        Ok(advanced.then(|| run.written.clone()))
    }

    pub(super) fn checkpoint_ranges(
        &self,
        id: &str,
        offsets: Vec<u64>,
        complete: bool,
    ) -> Result<()> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let apply = |record: &mut Record| {
            for (segment, offset) in record.download.segments.iter_mut().zip(offsets) {
                segment.written = offset;
            }
            record.download.bytes_written = record
                .download
                .segments
                .iter()
                .map(|segment| segment.written)
                .sum();
        };
        if complete && queue.records()[index].download.state == DownloadState::Downloading {
            // sync_all has finished. The very next transition (publish or a racing
            // pause/error) saves these same offsets. Keep the last durable checkpoint
            // on disk until then, rather than syncing the entire queue twice.
            apply(queue.record_mut(index));
            Ok(())
        } else {
            self.update(&mut queue, index, apply)
        }
    }
}
