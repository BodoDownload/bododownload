//! Keep the user's limit as a ceiling. Learn only an origin and a short-lived
//! stream count, never a path, credential, URL query or transfer identifier.
use crate::{Engine, Error, Result};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;

pub(crate) type History = Mutex<HashMap<String, Learned>>;
pub(super) const WINDOW: Duration = Duration::from_secs(4);
/// How long a refused count holds before trying one more connection.
const COOLDOWN: Duration = Duration::from_secs(30);
const LIFETIME: Duration = Duration::from_secs(300);
const LARGE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Learned {
    at: Instant,
    target: usize,
    /// The server refused more, rather than being no faster with them.
    refused: bool,
}

pub(super) struct Gate {
    origin: String,
    state: Mutex<State>,
    changed: Notify,
}

struct State {
    active: usize,
    target: usize,
    ceiling: usize,
    sample: Option<Sample>,
    refused: Option<Refused>,
}

/// A server can refuse connections because of a cap or a short outage. Only trying again
/// later tells them apart.
struct Refused {
    at: Instant,
    wait: Duration,
    /// Nothing was refused since the last increase.
    grew: bool,
    held: bool,
}

struct Sample {
    since: Instant,
    bytes: u64,
    previous: Option<(usize, f64)>,
}

impl Gate {
    pub(super) fn new(
        origin: String,
        ceiling: usize,
        missing: std::ops::Range<u64>,
        learned: Option<Learned>,
    ) -> Self {
        let remaining = missing.end.saturating_sub(missing.start);
        let adaptive = remaining >= LARGE && ceiling > 2 && learned.is_none();
        let target = if adaptive {
            // Half is enough to start with, and small files are done before the first comparison.
            (ceiling / 2).max(2)
        } else {
            learned.map_or(ceiling, |l| l.target).clamp(1, ceiling)
        };
        Self {
            origin,
            state: Mutex::new(State {
                active: 0,
                target,
                ceiling,
                sample: adaptive.then(|| Sample {
                    since: Instant::now(),
                    bytes: missing.start,
                    previous: None,
                }),
                refused: learned.filter(|l| l.refused).map(|_| Refused {
                    at: Instant::now(),
                    wait: COOLDOWN,
                    grew: false,
                    held: true,
                }),
            }),
            changed: Notify::new(),
        }
    }

    pub(super) fn for_file(
        engine: &Engine,
        url: &str,
        ceiling: usize,
        missing: std::ops::Range<u64>,
        automatic: bool,
    ) -> Result<Self> {
        let origin = reqwest::Url::parse(url)
            .map_err(|_| Error::InvalidUrl)?
            .origin()
            .ascii_serialization();
        let learned = engine
            .inner
            .tuning
            .lock()
            .expect("origin history")
            .get(&origin)
            .filter(|learned| learned.at.elapsed() < LIFETIME && automatic)
            .copied();
        Ok(Self::new(
            origin,
            ceiling,
            if automatic { missing } else { 0..0 },
            learned,
        ))
    }

    /// How many ranges may run at once.
    pub(super) fn width(&self) -> usize {
        self.state.lock().expect("range tuning").target
    }

    fn remember(&self, engine: &Engine, target: usize, refused: bool) {
        let mut history = engine.inner.tuning.lock().expect("origin history");
        history.retain(|_, learned| learned.at.elapsed() < LIFETIME);
        if history.len() < 64 || history.contains_key(&self.origin) {
            let learned = Learned {
                at: Instant::now(),
                target,
                refused,
            };
            history.insert(self.origin.clone(), learned);
        }
    }

    pub(super) async fn acquire(&self, stop: &CancellationToken) -> Result<Slot<'_>> {
        loop {
            if stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.state.lock().expect("range tuning");
                if state.active < state.target {
                    state.active += 1;
                    return Ok(Slot(self));
                }
            }
            tokio::select! {
                _ = stop.cancelled() => return Err(Error::Stopped),
                _ = changed => (),
            }
        }
    }

    /// A refused request steps aside for accepted ranges. No accepted
    /// connection is closed, and a lone worker can always make progress.
    pub(super) fn refused(&self, receiving: usize) {
        let mut state = self.state.lock().expect("range tuning");
        state.sample = None;
        let wait = match &state.refused {
            Some(last) if last.grew => (last.wait * 2).min(LIFETIME),
            Some(last) => last.wait,
            None => COOLDOWN,
        };
        state.refused = Some(Refused {
            at: Instant::now(),
            wait,
            grew: false,
            held: false,
        });
        state.target = state
            .target
            .saturating_sub(1)
            .max(receiving)
            .max(1)
            .min(state.ceiling);
    }

    /// Flushing and reconnecting between two waves must not count as a slower rate.
    pub(super) fn start_window(&self, bytes: u64) {
        if let Some(sample) = &mut self.state.lock().expect("range tuning").sample {
            sample.since = Instant::now();
            sample.bytes = bytes;
        }
    }

    /// Adjust the width to the measured rate. Returns how many ranges to stop.
    pub(super) fn sample(
        &self,
        engine: &Engine,
        bytes: u64,
        remaining: u64,
        receiving: usize,
        limited: bool,
    ) -> usize {
        let mut state = self.state.lock().expect("range tuning");
        let before = state.target;
        let changed = state.measure(bytes, remaining, receiving, limited);
        if changed && state.sample.is_none() && state.target < state.ceiling {
            self.remember(engine, state.target, false);
        }
        if state.recover(!limited && receiving >= before) {
            self.remember(engine, state.target, true);
        }
        if state.target > before {
            self.changed.notify_waiters();
        }
        before.saturating_sub(state.target)
    }
}

impl State {
    fn measure(&mut self, bytes: u64, remaining: u64, receiving: usize, limited: bool) -> bool {
        let Some(sample) = self.sample.take() else {
            return false;
        };
        let elapsed = sample.since.elapsed().as_secs_f64();
        let rate = bytes.saturating_sub(sample.bytes) as f64 / elapsed.max(0.001);
        if limited || receiving < self.target || rate == 0.0 {
            // This window says nothing about the width. Compare the next one instead.
            self.sample = Some(Sample {
                since: Instant::now(),
                bytes,
                ..sample
            });
            return false;
        }
        if let Some((previous, baseline)) = sample.previous {
            if rate < baseline * 1.12 {
                self.target = previous;
                return true;
            }
        }
        if self.target == self.ceiling {
            return true;
        }
        if remaining < 16 * 1024 * 1024 || (remaining as f64) < rate * WINDOW.as_secs_f64() {
            // A short tail can't provide another comparable window.
            self.target = self.ceiling;
            return false;
        }
        self.sample = Some(Sample {
            since: Instant::now(),
            bytes,
            previous: Some((self.target, rate)),
        });
        self.target = (self.target * 2).min(self.ceiling);
        true
    }
}

impl State {
    /// Try more connections some time after a refusal. Returns whether the refused count has
    /// held for a window, so that it is worth remembering.
    fn recover(&mut self, full: bool) -> bool {
        let Some(refused) = &mut self.refused else {
            return false;
        };
        let elapsed = refused.at.elapsed();
        let held = !refused.held && !refused.grew && elapsed >= WINDOW;
        refused.held |= held;
        if full && self.target < self.ceiling && elapsed >= refused.wait {
            let step = if refused.grew { self.target } else { 1 };
            self.target = (self.target + step).min(self.ceiling);
            refused.at = Instant::now();
            refused.grew = true;
        }
        held && self.target < self.ceiling
    }
}

pub(super) struct Slot<'a>(&'a Gate);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.state.lock().expect("range tuning").active -= 1;
        self.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const URL: &str = "https://example.invalid/first?temporary=1";

    #[tokio::test(start_paused = true)]
    async fn rate_samples_respect_ceiling_and_expire_per_origin() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().into()).unwrap();
        let make = |url, limit| Gate::for_file(&engine, url, limit, 0..LARGE, true).unwrap();
        let gate = make(URL, 8);
        assert_eq!(gate.width(), 4);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 1_000_000, LARGE, 4, false), 0);
        assert_eq!(gate.width(), 8);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 2_010_000, LARGE, 8, false), 4);
        assert_eq!(gate.width(), 4);
        assert_eq!(make("https://example.invalid/second", 16).width(), 4);
        assert_eq!(make("https://example.invalid:1234/second", 16).width(), 8);
        assert_eq!(make(URL, 1).width(), 1);
        tokio::time::advance(LIFETIME).await;
        let gate = make(URL, 16);
        assert_eq!(gate.width(), 8);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 1_000_000, LARGE, 8, false), 0);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 2_600_000, LARGE, 16, false), 0);
        assert_eq!(gate.width(), 16);
    }

    #[tokio::test(start_paused = true)]
    async fn refused_ranges_wait_for_a_live_slot_and_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().into()).unwrap();
        let gate = Gate::for_file(&engine, URL, 2, 0..LARGE, true).unwrap();
        let stop = CancellationToken::new();
        let first = gate.acquire(&stop).await.unwrap();
        gate.refused(1);
        assert!(tokio::time::timeout(WINDOW, gate.acquire(&stop))
            .await
            .is_err());
        stop.cancel();
        assert!(matches!(gate.acquire(&stop).await, Err(Error::Stopped)));
        drop(first);
        assert!(gate.acquire(&CancellationToken::new()).await.is_ok());
    }
    #[tokio::test(start_paused = true)]
    async fn an_unclear_window_or_a_resumed_file_does_not_end_the_comparison() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().into()).unwrap();
        let saved = 500_000_000;
        let gate = Gate::for_file(&engine, URL, 8, saved..saved + LARGE, true).unwrap();
        for (receiving, limited) in [(3, false), (4, true)] {
            tokio::time::advance(WINDOW).await;
            let bytes = saved + 1_000_000;
            assert_eq!(gate.sample(&engine, bytes, LARGE, receiving, limited), 0);
            assert_eq!(gate.width(), 4);
        }
        tokio::time::advance(WINDOW).await;
        gate.sample(&engine, saved + 2_000_000, LARGE, 4, false);
        assert_eq!(gate.width(), 8);
        tokio::time::advance(WINDOW).await;
        // Twice the previous rate, counted from the start of the file.
        gate.sample(&engine, saved + 4_000_000, LARGE, 8, false);
        assert_eq!(gate.width(), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn a_short_outage_does_not_lower_the_connections_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().into()).unwrap();
        let make = || Gate::for_file(&engine, URL, 8, 0..LARGE, true).unwrap();
        let gate = make();
        for _ in 0..6 {
            gate.refused(2);
        }
        assert_eq!(gate.width(), 2);
        // Nothing is known about the host until the lower count has held for a while.
        assert_eq!(make().width(), 4);
        tokio::time::advance(WINDOW).await;
        gate.sample(&engine, 1, LARGE, 2, false);
        let next = make();
        assert_eq!((gate.width(), next.width()), (2, 2));
        for expected in [3, 6, 8] {
            tokio::time::advance(COOLDOWN).await;
            for gate in [&gate, &next] {
                gate.sample(&engine, 1, LARGE, gate.width(), false);
                assert_eq!(gate.width(), expected);
            }
        }
        // A real cap refuses the extra connection each time, so ask less and less often.
        let capped = make();
        let mut quiet = COOLDOWN;
        capped.refused(4);
        for _ in 0..3 {
            let width = capped.width();
            tokio::time::advance(quiet - Duration::from_secs(1)).await;
            capped.sample(&engine, 1, LARGE, width, false);
            assert_eq!(capped.width(), width);
            tokio::time::advance(Duration::from_secs(1)).await;
            capped.sample(&engine, 1, LARGE, width, false);
            assert_eq!(capped.width(), width + 1);
            capped.refused(width);
            quiet *= 2;
        }
    }
}
