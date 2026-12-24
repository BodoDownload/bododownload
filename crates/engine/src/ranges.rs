//! Split work across connections and checkpoint only durable progress.

use crate::model::{segments_for, tail_split_counts, Record, MAX_STORED_SEGMENTS};
use crate::{DownloadState, Engine, Error, Result, Segment};
use tokio_util::sync::CancellationToken;

impl Engine {
    /// Where a range starts that is far behind all others.
    pub(super) fn outlying_range(&self, id: &str) -> Result<Option<u64>> {
        const MIN_PEER_BYTES: u64 = 6 * 1024 * 1024;
        const MIN_BYTES_TO_RESTART: u64 = 8 * 1024 * 1024;

        let queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let run = queue.running.get(id).expect("active run");
        // Large files start with fewer connections than ranges. Compare the ones that started.
        let every = run.active_streams == record.download.segments.len();
        let started: Vec<_> = run
            .written
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, bytes)| every || *bytes > 0)
            .collect();
        if started.len() < 3 || started.len() != run.active_streams {
            return Ok(None);
        }
        let Some(&(index, slowest)) = started.iter().min_by_key(|(_, bytes)| *bytes) else {
            return Ok(None);
        };
        let segment = &record.download.segments[index];
        let remaining = (segment.end - segment.start).saturating_sub(slowest);
        let healthy_peers = started.iter().all(|&(peer, bytes)| {
            peer == index || bytes >= MIN_PEER_BYTES.max(slowest.saturating_mul(4))
        });
        Ok((healthy_peers && remaining >= MIN_BYTES_TO_RESTART).then_some(segment.start))
    }

    /// Hand the far end of a running range to another connection. Every saved offset stays valid,
    /// so the journal can wait for the next checkpoint.
    pub(super) fn split_range(
        &self,
        id: &str,
        start: u64,
        split: impl FnOnce() -> Option<Segment>,
    ) -> Result<Option<Segment>> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let segments = &queue.records()[index].download.segments;
        if segments.len() >= MAX_STORED_SEGMENTS {
            let run = queue.running.get(id).expect("active run");
            let (merged, written) = merge_saved(segments, &run.written);
            if merged.len() >= MAX_STORED_SEGMENTS {
                return Ok(None);
            }
            queue.running.get_mut(id).expect("active run").written = written;
            queue.record_mut(index).download.segments = merged;
        }
        let Some(rest) = split() else {
            return Ok(None);
        };
        let segments = &mut queue.record_mut(index).download.segments;
        let position = position(segments, start);
        segments[position].end = rest.start;
        segments.insert(position + 1, rest.clone());
        let run = queue.running.get_mut(id).expect("active run");
        run.written.insert(position + 1, 0);
        Ok(Some(rest))
    }

    pub(super) fn redistribute_tails(
        &self,
        id: &str,
        stop: &CancellationToken,
        limit: usize,
    ) -> Result<Record> {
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
        let parts = tail_split_counts(&record.download.segments, &written, limit);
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

    /// Bytes this run has added so far.
    pub(super) fn gained(&self, id: &str) -> u64 {
        self.queue().running.get(id).map_or(0, |run| run.gained)
    }

    /// Count written bytes for the range that starts at `start`.
    pub(super) fn report(&self, id: &str, start: Option<u64>, bytes: u64) {
        let mut queue = self.queue();
        let segment = start.and_then(|start| {
            let segments = &queue.records()[queue.index(id).ok()?].download.segments;
            // A body of unknown length has no segments.
            (!segments.is_empty()).then(|| position(segments, start))
        });
        if let Some(run) = queue.running.get_mut(id) {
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

fn position(segments: &[Segment], start: u64) -> usize {
    segments.partition_point(|segment| segment.start < start)
}

/// Join neighbours that are completely saved. No connection uses them any more.
fn merge_saved(segments: &[Segment], written: &[u64]) -> (Vec<Segment>, Vec<u64>) {
    let mut merged: Vec<Segment> = Vec::with_capacity(segments.len());
    let mut offsets: Vec<u64> = Vec::with_capacity(segments.len());
    for (segment, &offset) in segments.iter().zip(written) {
        let saved = |segment: &Segment| segment.written == segment.end - segment.start;
        match merged
            .last_mut()
            .filter(|last| saved(last) && saved(segment))
        {
            Some(last) => {
                last.end = segment.end;
                last.written += segment.written;
                *offsets.last_mut().expect("merged offset") += offset;
            }
            None => {
                merged.push(segment.clone());
                offsets.push(offset);
            }
        }
    }
    (merged, offsets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_saved_neighbours_are_merged() {
        let segment = |start, end, written| Segment {
            start,
            end,
            written,
        };
        // The fourth range arrived, but only half of it is safe on disk.
        let segments = [
            segment(0, 10, 10),
            segment(10, 20, 10),
            segment(20, 30, 5),
            segment(30, 40, 5),
            segment(40, 50, 10),
            segment(50, 60, 10),
        ];
        let (merged, written) = merge_saved(&segments, &[10, 10, 7, 10, 10, 10]);
        let spans: Vec<_> = merged.iter().map(|s| (s.start, s.end, s.written)).collect();
        assert_eq!(spans, [(0, 20, 20), (20, 30, 5), (30, 40, 5), (40, 60, 20)]);
        assert_eq!(written, [20, 7, 10, 20]);
    }
}
