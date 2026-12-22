//! Keep the user's limit as a ceiling. Learn only an origin and a short-lived
//! stream count, never a path, credential, URL query or transfer identifier.
use crate::{Engine, Error, Result};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;

pub(crate) type History = Mutex<HashMap<String, (Instant, usize)>>;
pub(super) const WINDOW: Duration = Duration::from_secs(4);
const LIFETIME: Duration = Duration::from_secs(300);
const LARGE: u64 = 256 * 1024 * 1024;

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
        remaining: u64,
        learned: Option<usize>,
    ) -> Self {
        let adaptive = remaining >= LARGE && ceiling > 2 && learned.is_none();
        let target = if adaptive {
            (ceiling / 2).clamp(2, 8)
        } else {
            learned.unwrap_or(ceiling).clamp(1, ceiling)
        };
        Self {
            origin,
            state: Mutex::new(State {
                active: 0,
                target,
                ceiling,
                sample: adaptive.then(|| Sample {
                    since: Instant::now(),
                    bytes: 0,
                    previous: None,
                }),
            }),
            changed: Notify::new(),
        }
    }

    pub(super) fn for_file(
        engine: &Engine,
        url: &str,
        ceiling: usize,
        bytes: u64,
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
            .filter(|(at, _)| at.elapsed() < LIFETIME && automatic)
            .map(|(_, n)| *n);
        Ok(Self::new(
            origin,
            ceiling,
            if automatic { bytes } else { 0 },
            learned,
        ))
    }

    fn remember(&self, engine: &Engine, target: usize) {
        let mut history = engine.inner.tuning.lock().expect("origin history");
        history.retain(|_, (at, _)| at.elapsed() < LIFETIME);
        if history.len() < 64 || history.contains_key(&self.origin) {
            history.insert(self.origin.clone(), (Instant::now(), target));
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
    pub(super) fn refused(&self, engine: &Engine, receiving: usize) {
        let mut state = self.state.lock().expect("range tuning");
        state.sample = None;
        state.target = state
            .target
            .saturating_sub(1)
            .max(receiving)
            .max(1)
            .min(state.ceiling);
        self.remember(engine, state.target);
    }

    pub(super) fn sample(
        &self,
        engine: &Engine,
        bytes: u64,
        remaining: u64,
        receiving: usize,
        limited: bool,
    ) -> (bool, usize) {
        let mut state = self.state.lock().expect("range tuning");
        let before = state.target;
        let changed = state.measure(bytes, remaining, receiving, limited);
        if changed && state.sample.is_none() && state.target < state.ceiling {
            self.remember(engine, state.target);
        }
        if state.target > before {
            self.changed.notify_waiters();
        }
        (state.sample.is_some(), before.saturating_sub(state.target))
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
        let make = |url, limit| Gate::for_file(&engine, url, limit, LARGE, true).unwrap();
        let gate = make(URL, 8);
        let width = |gate: &Gate| gate.state.lock().unwrap().target;
        assert_eq!(width(&gate), 4);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 1_000_000, LARGE, 4, false), (true, 0));
        assert_eq!(width(&gate), 8);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 2_010_000, LARGE, 8, false), (false, 4));
        assert_eq!(width(&gate), 4);
        assert_eq!(width(&make("https://example.invalid/second", 16)), 4);
        assert_eq!(width(&make("https://example.invalid:1234/second", 16)), 8);
        assert_eq!(width(&make(URL, 1)), 1);
        tokio::time::advance(LIFETIME).await;
        let gate = make(URL, 16);
        assert_eq!(width(&gate), 8);
        tokio::time::advance(WINDOW).await;
        assert_eq!(gate.sample(&engine, 1_000_000, LARGE, 8, false), (true, 0));
        tokio::time::advance(WINDOW).await;
        assert_eq!(
            gate.sample(&engine, 2_600_000, LARGE, 16, false),
            (false, 0)
        );
        assert_eq!(width(&gate), 16);
    }

    #[tokio::test(start_paused = true)]
    async fn refused_ranges_wait_for_a_live_slot_and_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().into()).unwrap();
        let gate = Gate::for_file(&engine, URL, 2, LARGE, true).unwrap();
        let stop = CancellationToken::new();
        let first = gate.acquire(&stop).await.unwrap();
        gate.refused(&engine, 1);
        assert!(tokio::time::timeout(WINDOW, gate.acquire(&stop))
            .await
            .is_err());
        stop.cancel();
        assert!(matches!(gate.acquire(&stop).await, Err(Error::Stopped)));
        drop(first);
        assert!(gate.acquire(&CancellationToken::new()).await.is_ok());
    }
}
