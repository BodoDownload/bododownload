//! Watch how fast each connection is, and decide which one needs help from a spare one.
use super::span::{Span, MIN_PIECE};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How often the speeds are compared.
pub(super) const TICK: Duration = Duration::from_millis(500);
/// A shorter look than this says little about the current speed.
const SHORTEST_LOOK: Duration = Duration::from_millis(250);
/// How long a request gets to show its usual speed.
const WARM_UP: Duration = Duration::from_secs(1);
/// A repeated request gets longer before it can move again.
const SETTLE: Duration = Duration::from_secs(2);
const MAX_MOVES: usize = 4;
/// Help has to end a range this many seconds sooner.
const WORTH_HELPING: f64 = 0.25;
/// A range keeps at least this much. The new connection may turn out slower than expected.
const SMALLEST_SHARE: f64 = 0.25;
/// Seconds until a request is answered, before any was.
const USUAL_DELAY: f64 = 0.2;

pub(super) struct Pace {
    started: Instant,
    /// Bytes the file had when these requests started.
    before: u64,
    tracks: Vec<Track>,
    /// Seconds this server needs to answer a request.
    delay: Option<f64>,
}

pub(super) struct Track {
    pub(super) span: Arc<Span>,
    pub(super) request: Arc<RangeRequest>,
    /// Which of the shared connections this range uses.
    pub(super) lane: usize,
    /// The request that was measured, when, and how far it was.
    seen: Option<(Instant, Instant, u64)>,
    rate: Option<f64>,
    moves: usize,
    moved: Option<Instant>,
}

/// What a spare connection can do for the range that would finish last.
#[derive(Debug, PartialEq)]
pub(super) struct Help {
    pub(super) start: u64,
    /// Take over everything after this many more bytes.
    pub(super) keep: Option<u64>,
    /// Its own connection crawls. Ask for the rest again on another one.
    pub(super) again: bool,
}

pub(super) struct Situation {
    /// Bytes the file has now.
    pub(super) received: u64,
    /// How many ranges run at once.
    pub(super) width: usize,
    /// A speed limit applies, so a slow range says nothing about its connection.
    pub(super) limited: bool,
    /// Another request can use another connection.
    pub(super) movable: bool,
}

impl Track {
    /// Returns how long the server took, when it answered since the last look.
    fn look(&mut self, now: Instant) -> Option<Duration> {
        let state = self.span.state();
        let Some((asked, answered)) = state.asked.zip(state.answered) else {
            self.seen = None;
            self.rate = None;
            return None;
        };
        let new = self.seen.is_none_or(|(request, ..)| request != answered);
        let (at, position) = match self.seen {
            Some((request, at, position)) if request == answered => (at, position),
            _ => {
                self.rate = None;
                (answered, state.from)
            }
        };
        self.seen = Some((answered, at, position));
        let elapsed = now - at;
        if elapsed >= SHORTEST_LOOK {
            self.rate = Some((state.next - position) as f64 / elapsed.as_secs_f64());
            self.seen = Some((answered, now, state.next));
        }
        new.then(|| answered - asked)
    }

    /// The last measured speed, or none while it is too early to tell.
    fn speed(&self, now: Instant, patience: Duration) -> Option<f64> {
        let state = self.span.state();
        let asked = state.asked?;
        if self.moved.is_some_and(|moved| asked < moved) {
            return None;
        }
        if state.answered.is_none() {
            return (now - asked >= patience).then_some(0.0);
        }
        self.rate
    }

    fn can_move(&self, now: Instant, patience: Duration) -> bool {
        let wait = if self.moves == 0 {
            patience
        } else {
            patience.max(SETTLE)
        };
        self.moves < MAX_MOVES
            && self.moved.is_none_or(|moved| now - moved >= SETTLE)
            && self.span.state().asked.is_some_and(|at| now - at >= wait)
    }
}

impl Pace {
    pub(super) fn new(received: u64) -> Self {
        Self {
            started: Instant::now(),
            before: received,
            tracks: Vec::new(),
            delay: None,
        }
    }

    pub(super) fn add(&mut self, span: Arc<Span>, request: Arc<RangeRequest>, lane: usize) {
        self.tracks.push(Track {
            span,
            request,
            lane,
            seen: None,
            rate: None,
            moves: 0,
            moved: None,
        });
    }

    pub(super) fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Forget a finished range. Returns its connection, which is free now.
    pub(super) fn remove(&mut self, start: u64) -> Option<usize> {
        let index = self.tracks.iter().position(|t| t.span.start == start)?;
        Some(self.tracks.remove(index).lane)
    }

    /// Stop this request, so that its range asks for the rest again.
    pub(super) fn ask_again(&mut self, start: u64) -> Option<usize> {
        let track = self.tracks.iter_mut().find(|t| t.span.start == start)?;
        track.moves += 1;
        track.moved = Some(Instant::now());
        track.request.cancel();
        Some(track.lane)
    }

    pub(super) fn look(&mut self) {
        let now = Instant::now();
        for track in &mut self.tracks {
            if let Some(delay) = track.look(now) {
                let delay = delay.as_secs_f64();
                self.delay = Some(self.delay.map_or(delay, |usual| (usual + delay) / 2.0));
            }
        }
    }

    /// Find the range that would finish last, and what a spare connection can do about it.
    pub(super) fn help(&self, situation: &Situation) -> Option<Help> {
        let now = Instant::now();
        let gained = situation.received.saturating_sub(self.before) as f64;
        let elapsed = (now - self.started).as_secs_f64().max(0.001);
        let usual = (gained / elapsed / situation.width.max(1) as f64).max(1.0);
        let delay = self.delay.unwrap_or(USUAL_DELAY);
        let patience = WARM_UP.max(Duration::from_secs_f64(3.0 * delay));
        let mut slowest = None;
        let mut stuck = None;
        for track in &self.tracks {
            let state = track.span.state();
            let left = state.end - state.next;
            if left == 0 || state.asked.is_none() {
                continue;
            }
            let speed = track.speed(now, patience);
            let crawls = speed.is_some_and(|speed| {
                speed * 4.0 <= usual && (situation.movable || speed == 0.0) && !situation.limited
            }) && track.can_move(now, patience);
            let left = left as f64;
            let speed = speed.unwrap_or(usual).max(1.0);
            let seconds = left / speed;
            // Both parts should end together, and the new request first waits for its answer.
            let keep = if crawls {
                left / 2.0
            } else {
                let keep = speed * (usual * delay + left) / (usual + speed);
                keep.max(left * SMALLEST_SHARE)
            };
            let after = if crawls {
                delay + keep / usual
            } else {
                keep / speed
            };
            if left >= (2 * MIN_PIECE) as f64 && seconds - after >= WORTH_HELPING {
                if slowest.as_ref().is_none_or(|&(most, _)| seconds > most) {
                    let help = Help {
                        start: track.span.start,
                        keep: Some(keep as u64),
                        again: crawls,
                    };
                    slowest = Some((seconds, help));
                }
            } else if crawls && seconds >= 1.0 + delay {
                stuck = Some(Help {
                    start: track.span.start,
                    keep: None,
                    again: true,
                });
            }
        }
        slowest.map(|(_, help)| help).or(stuck)
    }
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

    fn pace(length: u64, count: usize) -> Pace {
        let mut pace = Pace::new(0);
        for (lane, segment) in segments_for(length, count).iter().enumerate() {
            let span = Arc::new(Span::new(segment));
            span.ask(0);
            pace.add(span, Arc::default(), lane);
        }
        pace
    }

    fn arrive(pace: &Pace, bytes: &[u64]) {
        for (track, &bytes) in pace.tracks().iter().zip(bytes) {
            if bytes > 0 {
                track.span.take(bytes as usize, u64::MAX);
            }
        }
    }

    fn situation(received: u64, width: usize) -> Situation {
        Situation {
            received,
            width,
            limited: false,
            movable: true,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_spare_connection_helps_the_range_that_would_finish_last() {
        let mut pace = pace(64 * MIB, 4);
        arrive(&pace, &[1, 1, 1, 1]);
        tokio::time::advance(TICK).await;
        // The second range has the most left, but the third one needs the most time.
        arrive(&pace, &[8 * MIB, 4 * MIB, 5 * MIB / 2, 12 * MIB]);
        pace.look();
        let help = pace.help(&situation(27 * MIB, 4)).unwrap();
        assert_eq!(help.start, 32 * MIB);
        assert!(!help.again);
        // The faster connection takes the larger part.
        let keep = help.keep.unwrap();
        assert!((3 * MIB..6 * MIB).contains(&keep), "{keep}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_range_that_is_nearly_done_is_left_alone() {
        let mut pace = pace(64 * MIB, 4);
        arrive(&pace, &[1, 1, 1, 1]);
        tokio::time::advance(TICK).await;
        arrive(&pace, &[10 * MIB; 4]);
        pace.look();
        assert_eq!(pace.help(&situation(40 * MIB, 4)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn help_that_would_arrive_too_late_is_not_called() {
        for (delay, helps) in [(50, true), (1500, false)] {
            let mut pace = pace(64 * MIB, 4);
            tokio::time::advance(Duration::from_millis(delay)).await;
            arrive(&pace, &[1, 1, 1, 1]);
            tokio::time::advance(TICK).await;
            // A second is left everywhere, and the server needs that long for one answer.
            arrive(&pace, &[4 * MIB; 4]);
            tokio::time::advance(TICK).await;
            arrive(&pace, &[4 * MIB; 4]);
            pace.look();
            let help = pace.help(&situation(32 * MIB, 4));
            assert_eq!(help.is_some(), helps, "{delay} ms: {help:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_crawling_range_also_asks_again_a_few_times() {
        let mut pace = pace(64 * MIB, 4);
        arrive(&pace, &[1, 1, 1, 1]);
        tokio::time::advance(TICK).await;
        arrive(&pace, &[4 * MIB, 4 * MIB, 4 * MIB, 0]);
        pace.look();
        // Too early to blame the connection, but the range gets help right away.
        let help = pace.help(&situation(12 * MIB, 4)).unwrap();
        assert_eq!((help.start, help.again), (48 * MIB, false));
        tokio::time::advance(TICK).await;
        arrive(&pace, &[4 * MIB, 4 * MIB, 4 * MIB, 0]);
        pace.look();
        for start in [0, 16 * MIB, 32 * MIB] {
            pace.remove(start);
        }
        for _ in 0..MAX_MOVES {
            let help = pace.help(&situation(24 * MIB, 4)).unwrap();
            assert_eq!((help.start, help.again), (48 * MIB, true));
            pace.ask_again(help.start);
            // The new request gets time to pick up speed.
            pace.tracks()[0].span.ask(1);
            pace.look();
            assert!(pace.help(&situation(24 * MIB, 4)).is_none_or(|h| !h.again));
            tokio::time::advance(SETTLE).await;
            pace.look();
        }
        assert!(!pace.help(&situation(24 * MIB, 4)).unwrap().again);
    }

    #[tokio::test(start_paused = true)]
    async fn a_short_rest_that_stalls_asks_again_without_a_split() {
        let mut pace = pace(16 * MIB, 4);
        let rest = MIN_PIECE;
        arrive(&pace, &[4 * MIB, 4 * MIB, 4 * MIB, 4 * MIB - rest]);
        tokio::time::advance(WARM_UP).await;
        pace.look();
        tokio::time::advance(TICK).await;
        pace.look();
        let received = 16 * MIB - rest;
        let stuck = Help {
            start: 12 * MIB,
            keep: None,
            again: true,
        };
        assert_eq!(pace.help(&situation(received, 4)), Some(stuck));
        // A shared connection cannot be blamed for a range that still moves.
        let shared = Situation {
            movable: false,
            ..situation(received, 4)
        };
        assert!(pace.help(&shared).is_some());
        arrive(&pace, &[0, 0, 0, 1024]);
        tokio::time::advance(TICK).await;
        pace.look();
        assert_eq!(pace.help(&shared), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_speed_limit_never_makes_a_range_ask_again() {
        let mut pace = pace(64 * MIB, 4);
        arrive(&pace, &[8 * MIB, 8 * MIB, 8 * MIB, 1]);
        tokio::time::advance(WARM_UP).await;
        pace.look();
        let limited = Situation {
            limited: true,
            ..situation(24 * MIB, 4)
        };
        assert!(!pace.help(&limited).unwrap().again);
        assert!(pace.help(&situation(24 * MIB, 4)).unwrap().again);
    }
}
