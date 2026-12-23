//! Spot ranges that crawl while the rest of the file arrives fast, and judge how long is left.
use crate::model::{Record, Segment};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How often the ranges are compared.
pub(super) const TICK: Duration = Duration::from_millis(500);
/// How long the ranges get to show their usual speed first.
const WARM_UP: Duration = Duration::from_secs(1);
/// A new request gets this long to pick up speed before it can move again.
const SETTLE: Duration = Duration::from_secs(2);
const MAX_MOVES: usize = 4;
/// Splitting stops every request and flushes the file. That takes longer than it saves near the end.
const WORTH_SPLITTING: f64 = 2.0;
/// A shorter look than this says little about the current speed.
const SHORTEST_LOOK: Duration = Duration::from_millis(200);

pub(super) struct Pace {
    started: Instant,
    /// Bytes the file had when these requests started.
    before: u64,
    checked: Instant,
    written: Vec<u64>,
    /// Bytes per second in the last full look.
    recent: f64,
    /// How often each range moved, and when it last asked again.
    moved: HashMap<usize, (usize, Instant)>,
}

impl Pace {
    pub(super) fn new(record: &Record) -> Self {
        Self::from_segments(&record.download.segments)
    }

    fn from_segments(segments: &[Segment]) -> Self {
        let written: Vec<_> = segments.iter().map(|segment| segment.written).collect();
        let now = Instant::now();
        Self {
            started: now,
            before: written.iter().sum(),
            checked: now,
            written,
            recent: 0.0,
            moved: HashMap::new(),
        }
    }

    /// This range asked again for another reason. Let it settle too.
    pub(super) fn restarted(&mut self, index: usize) {
        self.moved.entry(index).or_insert((0, self.started)).1 = Instant::now();
    }

    /// Judged by the current speed, since what is left may have stalled.
    pub(super) fn nearly_done(&self, segments: &[Segment], written: &[u64]) -> bool {
        let size: u64 = segments.iter().map(|s| s.end - s.start).sum();
        let left = size.saturating_sub(written.iter().sum());
        let rate = if self.checked.elapsed() >= SHORTEST_LOOK {
            speed(&self.written, written, self.checked)
        } else {
            self.recent
        };
        (left as f64) < rate * WORTH_SPLITTING
    }

    /// The ranges to ask for again on another connection. Call this once per tick. `width` is how
    /// many ranges run at once, and `spare` whether fewer than that are left.
    pub(super) fn lagging(
        &mut self,
        segments: &[Segment],
        written: &[u64],
        width: usize,
        spare: bool,
    ) -> Vec<usize> {
        let gained = written.iter().sum::<u64>().saturating_sub(self.before);
        let usual = per_second(gained, self.started) / width.max(1) as f64;
        self.recent = speed(&self.written, written, self.checked);
        let window = self.checked.elapsed().as_secs_f64().max(0.001);
        let before = std::mem::replace(&mut self.written, written.to_vec());
        self.checked = Instant::now();
        if !spare || self.started.elapsed() < WARM_UP {
            return Vec::new();
        }
        let mut lagging = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            let left = (segment.end - segment.start).saturating_sub(written[index]);
            let rate = written[index].saturating_sub(before[index]) as f64 / window;
            if left == 0 || rate * 4.0 > usual || (left as f64) < rate {
                continue;
            }
            let last = self.moved.get(&index).copied();
            if last.is_none_or(|(moves, at)| moves < MAX_MOVES && at.elapsed() >= SETTLE) {
                let moves = last.map_or(0, |(moves, _)| moves) + 1;
                self.moved.insert(index, (moves, Instant::now()));
                lagging.push(index);
            }
        }
        lagging
    }
}

fn per_second(bytes: u64, since: Instant) -> f64 {
    bytes as f64 / since.elapsed().as_secs_f64().max(0.001)
}

fn speed(before: &[u64], now: &[u64], since: Instant) -> f64 {
    let gained = now.iter().sum::<u64>().saturating_sub(before.iter().sum());
    per_second(gained, since)
}

/// Stops the current request of one range. Its worker then asks for the rest of the range.
#[derive(Default)]
pub(super) struct RangeRequest(Mutex<CancellationToken>);

impl RangeRequest {
    pub(super) fn renew(&self, stop: &CancellationToken) -> CancellationToken {
        let token = stop.child_token();
        *self.0.lock().expect("range request") = token.clone();
        token
    }

    pub(super) fn cancel(&self) {
        self.0.lock().expect("range request").cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::segments_for;
    const MIB: u64 = 1024 * 1024;

    #[tokio::test(start_paused = true)]
    async fn a_crawling_range_moves_a_few_times_once_connections_are_spare() {
        let segments = segments_for(256 * MIB, 4);
        let mut pace = Pace::from_segments(&segments);
        let mut written = vec![32 * MIB, 32 * MIB, 32 * MIB, MIB];
        tokio::time::advance(WARM_UP).await;
        // Every connection is busy, so there is nowhere better to go.
        assert!(pace.lagging(&segments, &written, 4, false).is_empty());
        written = vec![64 * MIB, 64 * MIB, 64 * MIB, MIB + 1024];
        tokio::time::advance(TICK).await;
        assert_eq!(pace.lagging(&segments, &written, 4, true), [3]);
        // The new request gets time to pick up speed.
        tokio::time::advance(TICK).await;
        assert!(pace.lagging(&segments, &written, 4, true).is_empty());
        for _ in 1..MAX_MOVES {
            tokio::time::advance(SETTLE).await;
            assert_eq!(pace.lagging(&segments, &written, 4, true), [3]);
        }
        tokio::time::advance(SETTLE).await;
        assert!(pace.lagging(&segments, &written, 4, true).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_range_that_just_asked_again_settles_first() {
        let segments = segments_for(256 * MIB, 4);
        let mut pace = Pace::from_segments(&segments);
        let written = vec![64 * MIB, 64 * MIB, 64 * MIB, MIB];
        tokio::time::advance(WARM_UP).await;
        pace.lagging(&segments, &written, 4, false);
        pace.restarted(3);
        tokio::time::advance(TICK).await;
        assert!(pace.lagging(&segments, &written, 4, true).is_empty());
        tokio::time::advance(SETTLE).await;
        assert_eq!(pace.lagging(&segments, &written, 4, true), [3]);
    }

    #[tokio::test(start_paused = true)]
    async fn healthy_and_nearly_finished_ranges_stay_where_they_are() {
        let segments = segments_for(256 * MIB, 4);
        let mut pace = Pace::from_segments(&segments);
        tokio::time::advance(SETTLE).await;
        let written = vec![64 * MIB, 64 * MIB, 30 * MIB, 64 * MIB - 1024];
        assert!(pace.lagging(&segments, &written, 4, true).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_long_rest_is_worth_splitting() {
        let segments = segments_for(256 * MIB, 4);
        let mut pace = Pace::from_segments(&segments);
        tokio::time::advance(WARM_UP).await;
        assert!(pace.nearly_done(&segments, &[32 * MIB; 4]));
        assert!(!pace.nearly_done(&segments, &[8 * MIB; 4]));
        assert!(!pace.nearly_done(&segments, &[0; 4]));
        pace.lagging(&segments, &[32 * MIB; 4], 4, false);
        assert!(pace.nearly_done(&segments, &[32 * MIB; 4]));
        // Fast until now, but nothing has arrived since.
        tokio::time::advance(TICK).await;
        assert!(!pace.nearly_done(&segments, &[32 * MIB; 4]));
    }
}
