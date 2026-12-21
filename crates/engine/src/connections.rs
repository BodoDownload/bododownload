//! Fair per-origin and global stream permits, including cancellation and yielding.

use crate::{DownloadState, Engine, Error, Queue, Result, MAX_CONNECTIONS, STREAMS_PER_ORIGIN};
use reqwest::Url;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

/// How long a range request keeps its connection before it steps aside for a waiting download.
const YIELD_AFTER: Duration = Duration::from_secs(4);

impl Engine {
    /// The app persists this preference and supplies it again before starting its queue.
    /// Only HTTP range workers subscribe. Sequential bodies must never be restarted.
    pub fn set_default_connections(&self, count: usize) -> Result<()> {
        if !(1..=MAX_CONNECTIONS).contains(&count) {
            return Err(Error::InvalidConnectionCount);
        }
        let mut queue = self.queue();
        if queue.default_connections.replace(count) != Some(count) {
            for id in queue.running.keys() {
                if let Ok(index) = queue.index(id) {
                    queue.notify_range_limit(index);
                }
            }
        }
        Ok(())
    }

    pub fn connection_override(&self, id: &str) -> Result<Option<usize>> {
        let queue = self.queue();
        Ok(queue.records()[queue.index(id)?].connection_override)
    }

    pub fn set_connection_override(&self, id: &str, count: Option<usize>) -> Result<()> {
        if count.is_some_and(|n| !(1..=MAX_CONNECTIONS).contains(&n)) {
            return Err(Error::InvalidConnectionCount);
        }
        let mut queue = self.queue();
        let index = queue.index(id)?;
        let record = &queue.records()[index];
        let state = record.download.state;
        if matches!(
            state,
            DownloadState::Completed | DownloadState::Canceled | DownloadState::Finalizing
        ) {
            return Err(Error::InvalidState(state));
        }
        if record.connection_override != count {
            self.update(&mut queue, index, |record| {
                record.connection_override = count
            })?;
            queue.notify_range_limit(index);
        }
        Ok(())
    }

    pub(super) fn watch_range_limit(&self, id: &str) -> Result<watch::Receiver<usize>> {
        let mut queue = self.queue();
        let record = &queue.records()[queue.index(id)?];
        let (sender, receiver) = watch::channel(record.connection_limit(queue.default_connections));
        queue.running.get_mut(id).expect("active run").range_limit = Some(sender);
        Ok(receiver)
    }

    pub(super) async fn stream_permits(
        &self,
        url: &Url,
        id: Option<&str>,
        stop: &CancellationToken,
    ) -> Result<Permits> {
        let origin = {
            let mut origins = self.inner.origins.lock().expect("origin map poisoned");
            origins.retain(|_, semaphore| semaphore.strong_count() != 0);
            let key = url.origin().ascii_serialization();
            if let Some(origin) = origins.get(&key).and_then(Weak::upgrade) {
                origin
            } else {
                let pool = Pool::new(STREAMS_PER_ORIGIN);
                origins.insert(key, Arc::downgrade(&pool));
                pool
            }
        };
        let key = id.unwrap_or_default();
        let origin = origin.acquire(key, stop).await?;
        let global = self.inner.streams.acquire(key, stop).await?;
        Ok(Permits {
            origin,
            global,
            since: tokio::time::Instant::now(),
        })
    }
}

impl Queue {
    fn notify_range_limit(&self, index: usize) {
        let record = &self.records()[index];
        let Some(sender) = self
            .running
            .get(&record.download.id)
            .and_then(|run| run.range_limit.as_ref())
        else {
            return;
        };
        let limit = record.connection_limit(self.default_connections);
        sender.send_if_modified(|old| std::mem::replace(old, limit) != limit);
    }
}

/// A connection limit that knows which download holds and waits for each slot. One download
/// holding every connection to a site would otherwise keep the next one from even checking its link.
///
/// A freed slot goes to a chosen waiter, not the one that queued first: downloads that already
/// hold connections keep range requests queued, and a slot given up for a newcomer must reach it.
pub(crate) struct Pool {
    state: Mutex<PoolState>,
}

struct PoolState {
    free: usize,
    shares: HashMap<String, Share>,
    waiters: VecDeque<Waiter>,
    next_ticket: u64,
}

struct Waiter {
    ticket: u64,
    key: String,
    grant: oneshot::Sender<Slot>,
}

#[derive(Default)]
struct Share {
    held: usize,
    /// Held slots already promised away that have not been given back yet.
    releasing: usize,
    waiting: usize,
    /// Slots running requests of other downloads already promised to give up for this one.
    promised: usize,
}

impl PoolState {
    /// Forget a key that neither holds nor waits for a slot.
    fn tidy(&mut self, key: &str) {
        if self
            .shares
            .get(key)
            .is_some_and(|share| share.held == 0 && share.waiting == 0)
        {
            self.shares.remove(key);
        }
    }

    /// The waiter a freed slot goes to: one a slot was promised to first, then the one whose
    /// download holds the fewest slots, the earliest on a tie.
    fn next_waiter(&self) -> Option<usize> {
        self.waiters
            .iter()
            .enumerate()
            .min_by_key(|(index, waiter)| {
                let share = &self.shares[&waiter.key];
                (share.promised == 0, share.held, *index)
            })
            .map(|(index, _)| index)
    }
}

impl Pool {
    pub(super) fn new(size: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PoolState {
                free: size,
                shares: HashMap::new(),
                waiters: VecDeque::new(),
                next_ticket: 0,
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().expect("pool poisoned")
    }

    fn slot(self: &Arc<Self>, key: String) -> Slot {
        Slot {
            pool: Arc::clone(self),
            key,
            releasing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Requests without a download (link checks) share one key and hold nothing for long.
    async fn acquire(self: &Arc<Self>, key: &str, stop: &CancellationToken) -> Result<Slot> {
        /// Leaves the queue when the wait ends without a slot.
        struct Queued<'a>(&'a Pool, u64);
        impl Drop for Queued<'_> {
            fn drop(&mut self) {
                let mut state = self.0.state();
                let Some(index) = state
                    .waiters
                    .iter()
                    .position(|waiter| waiter.ticket == self.1)
                else {
                    return;
                };
                let waiter = state.waiters.remove(index).expect("queued waiter");
                let share = state.shares.get_mut(&waiter.key).expect("waiting share");
                share.waiting -= 1;
                share.promised = share.promised.min(share.waiting);
                state.tidy(&waiter.key);
            }
        }

        let (mut granted, ticket) = {
            let mut guard = self.state();
            let state = &mut *guard;
            let share = state.shares.entry(key.to_owned()).or_default();
            if state.free > 0 {
                share.held += 1;
                state.free -= 1;
                return Ok(self.slot(key.to_owned()));
            }
            share.waiting += 1;
            let (grant, granted) = oneshot::channel();
            let ticket = state.next_ticket;
            state.next_ticket += 1;
            state.waiters.push_back(Waiter {
                ticket,
                key: key.to_owned(),
                grant,
            });
            (granted, ticket)
        };
        // Declared after the receiver, so it leaves the queue before a slot sent too late is
        // dropped with the receiver and handed on.
        let _queued = Queued(self, ticket);
        tokio::select! {
            biased;
            _ = stop.cancelled() => Err(Error::Stopped),
            slot = &mut granted => slot.map_err(|_| Error::Worker),
        }
    }

    /// Promise this slot to a waiting download that holds at least two fewer slots than `key`.
    /// The gap of two stops two downloads from trading the same slot back and forth.
    fn yield_from(&self, slot: &Slot) -> bool {
        let key = slot.key.as_str();
        let mut state = self.state();
        let mine = state
            .shares
            .get(key)
            .map_or(0, |share| share.held - share.releasing);
        let Some(other) = state
            .shares
            .iter_mut()
            .filter(|(other, share)| other.as_str() != key && share.waiting > share.promised)
            .map(|(_, share)| share)
            .filter(|share| share.held + share.promised + 2 <= mine)
            .min_by_key(|share| share.held + share.promised)
        else {
            return false;
        };
        other.promised += 1;
        drop(state);
        self.release(slot);
        true
    }

    /// Count `slot` as already gone, so the next check does not give away a slot twice.
    fn release(&self, slot: &Slot) {
        if !slot
            .releasing
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            if let Some(share) = self.state().shares.get_mut(&slot.key) {
                share.releasing += 1;
            }
        }
    }
}

/// One held slot of a pool; giving it back hands it to the next waiter.
struct Slot {
    pool: Arc<Pool>,
    key: String,
    releasing: std::sync::atomic::AtomicBool,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        if let Some(share) = state.shares.get_mut(&self.key) {
            share.held -= 1;
            if *self.releasing.get_mut() {
                share.releasing -= 1;
            }
        }
        state.tidy(&self.key);
        let Some(index) = state.next_waiter() else {
            state.free += 1;
            return;
        };
        let waiter = state.waiters.remove(index).expect("chosen waiter");
        let share = state.shares.get_mut(&waiter.key).expect("waiting share");
        share.waiting -= 1;
        share.promised = share.promised.saturating_sub(1);
        share.held += 1;
        drop(state);
        // A waiter that stopped in between drops this slot, which hands it on again.
        let _ = waiter.grant.send(self.pool.slot(waiter.key));
    }
}

/// The site and global connection slots one request holds.
pub(crate) struct Permits {
    origin: Slot,
    global: Slot,
    since: tokio::time::Instant,
}

impl Permits {
    /// True when this request has had its turn and a download with fewer connections waits.
    pub(crate) fn should_yield(&self) -> bool {
        if self.since.elapsed() < YIELD_AFTER {
            return false;
        }
        if self.origin.pool.yield_from(&self.origin) {
            self.global.pool.release(&self.global);
            true
        } else if self.global.pool.yield_from(&self.global) {
            self.origin.pool.release(&self.origin);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slot_given_up_for_a_newcomer_skips_requests_queued_before_it() {
        let pool = Pool::new(8);
        let stop = CancellationToken::new();
        let mut first = Vec::new();
        for _ in 0..3 {
            first.push(pool.acquire("first", &stop).await.unwrap());
        }
        let mut second = Vec::new();
        for _ in 0..5 {
            second.push(pool.acquire("second", &stop).await.unwrap());
        }
        let wait = |key: &'static str| {
            let pool = Arc::clone(&pool);
            let stop = stop.clone();
            tokio::spawn(async move { pool.acquire(key, &stop).await })
        };
        // Both holders queue range requests before the newcomer checks its link.
        let queued = [wait("first"), wait("first"), wait("second")];
        tokio::task::yield_now().await;
        let newcomer = wait("");
        tokio::task::yield_now().await;

        let slot = second.pop().unwrap();
        assert!(pool.yield_from(&slot));
        drop(slot);
        let granted = tokio::time::timeout(Duration::from_secs(1), newcomer)
            .await
            .expect("the newcomer did not get the slot")
            .unwrap()
            .unwrap();
        assert_eq!(granted.key, "");
        assert!(queued.iter().all(|task| !task.is_finished()));

        // No other download is now two or more slots behind, so nothing more is given up.
        assert!(!pool.yield_from(&second[0]));
        stop.cancel();
        for task in queued {
            assert!(matches!(task.await.unwrap(), Err(Error::Stopped)));
        }
        drop((first, second, granted));
        let state = pool.state();
        assert_eq!(state.free, 8);
        assert!(state.shares.is_empty() && state.waiters.is_empty());
    }
}
