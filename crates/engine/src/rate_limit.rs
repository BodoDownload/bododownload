use crate::{Error, Result};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::Duration;
use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;

const UNITS_PER_BYTE: u128 = 1_000_000_000;
const BURST_NANOS: u128 = 25_000_000;
const MAX_GRANT_BYTES: u64 = 64 * 1024;

pub(crate) struct RateLimit {
    enabled: AtomicBool,
    budget: Mutex<Budget>,
    changed: Notify,
}

struct Budget {
    bytes_per_second: u64,
    credit: u128,
    updated_at: Instant,
}

impl RateLimit {
    pub(crate) fn new(bytes_per_second: Option<u64>) -> Self {
        Self {
            enabled: AtomicBool::new(bytes_per_second.is_some()),
            budget: Mutex::new(Budget::new(bytes_per_second)),
            changed: Notify::new(),
        }
    }

    pub(crate) fn set(&self, bytes_per_second: Option<u64>) {
        let mut budget = self.budget.lock().expect("transfer budget");
        if budget.bytes_per_second == bytes_per_second.unwrap_or_default() {
            return;
        }
        *budget = Budget::new(bytes_per_second);
        self.enabled
            .store(bytes_per_second.is_some(), Ordering::Release);
        self.changed.notify_waiters();
    }

    pub(crate) async fn acquire(&self, mut bytes: u64, stop: &CancellationToken) -> Result<()> {
        // The unlimited path adds only an atomic read to each received chunk.
        if !self.enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        while bytes > 0 {
            if stop.is_cancelled() {
                return Err(Error::Stopped);
            }
            let changed = self.changed.notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            let grant = self
                .budget
                .lock()
                .expect("transfer budget")
                .take(bytes, Instant::now());
            match grant {
                Ok(granted) => bytes -= granted,
                Err(wait) => tokio::select! {
                    biased;
                    _ = stop.cancelled() => return Err(Error::Stopped),
                    _ = &mut changed => {},
                    _ = tokio::time::sleep(wait) => {},
                },
            }
        }
        Ok(())
    }
}

impl Budget {
    fn new(bytes_per_second: Option<u64>) -> Self {
        Self {
            bytes_per_second: bytes_per_second.unwrap_or_default(),
            credit: 0,
            updated_at: Instant::now(),
        }
    }

    fn take(&mut self, bytes: u64, now: Instant) -> std::result::Result<u64, Duration> {
        let rate = self.bytes_per_second as u128;
        if rate == 0 {
            return Ok(bytes);
        }
        let capacity = (rate * BURST_NANOS).max(UNITS_PER_BYTE);
        let elapsed = now.duration_since(self.updated_at).as_nanos();
        self.updated_at = now;
        self.credit = self
            .credit
            .saturating_add(elapsed.saturating_mul(rate))
            .min(capacity);

        let grant = bytes
            .min(MAX_GRANT_BYTES)
            .min((capacity / UNITS_PER_BYTE) as u64);
        let required = u128::from(grant) * UNITS_PER_BYTE;
        if self.credit >= required {
            self.credit -= required;
            return Ok(grant);
        }
        let wait = (required - self.credit).div_ceil(rate);
        Err(Duration::from_nanos(wait as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn workers_share_a_bounded_budget_without_discarding_partial_credit() {
        let mut budget = Budget::new(Some(1000));
        let start = budget.updated_at;
        let later = start + Duration::from_millis(500);
        assert_eq!(budget.take(20, later), Ok(20));
        assert_eq!(budget.take(20, later), Err(Duration::from_millis(15)));
        assert_eq!(
            budget.take(20, later + Duration::from_millis(14)),
            Err(Duration::from_millis(1))
        );
        assert_eq!(budget.take(20, later + Duration::from_millis(15)), Ok(20));
        assert_eq!(
            budget.take(20, later + Duration::from_millis(15)),
            Err(Duration::from_millis(20))
        );
    }

    #[tokio::test]
    async fn a_live_rate_change_and_pause_release_waiting_workers() {
        let budget = Arc::new(RateLimit::new(Some(1)));
        let stop = CancellationToken::new();
        let stopped = {
            let budget = Arc::clone(&budget);
            let stop = stop.clone();
            tokio::spawn(async move { budget.acquire(1, &stop).await })
        };
        let enabled = {
            let budget = Arc::clone(&budget);
            tokio::spawn(async move { budget.acquire(100, &CancellationToken::new()).await })
        };
        tokio::task::yield_now().await;
        assert!(!stopped.is_finished());
        assert!(!enabled.is_finished());
        stop.cancel();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(500), stopped)
                .await
                .unwrap()
                .unwrap(),
            Err(Error::Stopped)
        ));
        budget.set(None);
        tokio::time::timeout(Duration::from_millis(500), enabled)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
