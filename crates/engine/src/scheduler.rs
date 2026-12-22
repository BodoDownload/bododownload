use crate::{Control, Download, DownloadState, Engine, Error, Queue, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub const MAX_ACTIVE: usize = 20;

/// Local minutes since midnight. An overnight window ends the following day.
/// Both bounds are absent for all-day operation. The end is exclusive.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TransferPolicy {
    pub start_minute: Option<u16>,
    pub end_minute: Option<u16>,
    pub wifi_only: bool,
    pub charging_only: bool,
}

/// Latest native observations. Unknown network access allows ordinary HTTP
/// transfers. Explicit Wi-Fi and power restrictions require positive evidence.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Conditions {
    pub minute: u16,
    pub online: Option<bool>,
    pub wifi: Option<bool>,
    pub charging: Option<bool>,
}

impl TransferPolicy {
    fn validate(self) -> Result<()> {
        match (self.start_minute, self.end_minute) {
            (None, None) => Ok(()),
            (Some(a), Some(b)) if a < 1440 && b < 1440 && a != b => Ok(()),
            _ => Err(Error::InvalidSchedule),
        }
    }

    fn waiting_reason(self, snapshot: Option<Conditions>) -> Option<&'static str> {
        let conditions = snapshot.unwrap_or_default();
        if conditions.online == Some(false) {
            return Some("Waiting for network");
        }
        if self.wifi_only && conditions.wifi != Some(true) {
            return Some("Waiting for Wi-Fi");
        }
        if self.charging_only && conditions.charging != Some(true) {
            return Some("Waiting for power");
        }
        if let (Some(start), Some(end)) = (self.start_minute, self.end_minute) {
            let minute = conditions.minute;
            let inside = if start < end {
                (start..end).contains(&minute)
            } else {
                minute >= start || minute < end
            };
            if snapshot.is_none() || !inside {
                return Some("Outside download hours");
            }
        }
        None
    }
}

// HTTP retries short interruptions in place. Longer outages should free
// the queue slot so an unrelated host can still make progress.
pub(super) struct Recovery {
    attempt: usize,
    pub(super) deadline: Instant,
}

impl Queue {
    pub(super) fn waiting_reason(&self) -> Option<&'static str> {
        self.settings
            .transfer_policy
            .waiting_reason(self.conditions)
    }

    fn enforce_conditions(&self) {
        let blocked = self.waiting_reason().is_some();
        for (id, run) in &self.running {
            // A native worker must yield to the engine when a newly enabled
            // restriction requires shared bandwidth or future policy checks.
            // The system waits for the network by itself, and stopping it would
            // throw away everything it has received.
            let yields = if run.native {
                !self.settings.allows_native_worker()
            } else {
                blocked
            };
            if yields
                && !run.arrived
                && run.checking_digest.is_none()
                && run.control.action() == 0
                && (run.uses_network
                    || self.index(id).is_ok_and(|index| {
                        matches!(
                            self.records()[index].download.state,
                            DownloadState::Queued
                                | DownloadState::Preparing
                                | DownloadState::Downloading
                        )
                    }))
            {
                run.control.request(Control::DEFER);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub max_active: usize,
    pub queue_held: bool,
    pub transfer_policy: TransferPolicy,
    pub speed_limit_bytes_per_second: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_active: 3,
            queue_held: false,
            transfer_policy: TransferPolicy::default(),
            speed_limit_bytes_per_second: None,
        }
    }
}

impl Settings {
    pub(super) fn allows_native_worker(self) -> bool {
        self.speed_limit_bytes_per_second.is_none()
            && self.transfer_policy == TransferPolicy::default()
    }

    pub(crate) fn validate(self) -> Result<Self> {
        if !(1..=MAX_ACTIVE).contains(&self.max_active) {
            return Err(Error::InvalidActiveCount);
        }
        if self.speed_limit_bytes_per_second == Some(0) {
            return Err(Error::InvalidSpeedLimit);
        }
        self.transfer_policy.validate()?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
pub enum QueueMove {
    Edge(QueueEdge),
    Index(usize),
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueEdge {
    Front,
    Back,
}

impl QueueMove {
    pub(super) fn index(self, count: usize) -> Result<usize> {
        match self {
            Self::Edge(QueueEdge::Front) => Ok(0),
            Self::Edge(QueueEdge::Back) => Ok(count - 1),
            Self::Index(index) if index < count => Ok(index),
            Self::Index(_) => Err(Error::InvalidQueuePosition),
        }
    }
}

impl Engine {
    pub fn transfer_policy(&self) -> TransferPolicy {
        self.queue().settings.transfer_policy
    }

    pub fn set_transfer_policy(&self, policy: TransferPolicy) -> Result<()> {
        self.update_settings(|settings| settings.transfer_policy = policy)?;
        self.dispatch_if_running();
        Ok(())
    }

    /// Set before start_queued and on changes to local time, network or power.
    /// Dispatch needs the Tokio runtime, as with set_queue_held.
    pub fn set_conditions(&self, conditions: Conditions) -> Result<()> {
        if conditions.minute >= 1440 {
            return Err(Error::InvalidSchedule);
        }
        let mut queue = self.queue();
        let previous = queue.conditions.replace(conditions);
        if previous == Some(conditions) {
            return Ok(());
        }
        if conditions.online == Some(true) && previous.is_some_and(|last| last.online != Some(true))
        {
            for recovery in queue.recovery.values_mut() {
                recovery.deadline = Instant::now();
                recovery.attempt = 0;
            }
        }
        queue.enforce_conditions();
        drop(queue);
        self.dispatch_if_running();
        Ok(())
    }

    pub fn waiting_reason(&self) -> Option<&'static str> {
        self.queue().waiting_reason()
    }

    pub(super) fn retry_later(&self, queue: &mut Queue, id: &str, error: &Error) -> bool {
        // Native hosts opt into background recovery by supplying conditions.
        // Never retry HTTP rejections, expired links, storage or integrity errors.
        if queue.conditions.is_none() || !error.interrupted_network() {
            return false;
        }
        const DELAYS: [u64; 3] = [10, 30, 120];
        let attempt = queue.recovery.get(id).map_or(0, |r| r.attempt);
        let Some(&seconds) = DELAYS.get(attempt) else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(seconds);
        queue.recovery.insert(
            id.to_owned(),
            Recovery {
                attempt: attempt + 1,
                deadline,
            },
        );
        let inner = Arc::downgrade(&self.inner);
        let id = id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(inner) = inner.upgrade() {
                let engine = Engine { inner };
                let due = engine
                    .queue()
                    .recovery
                    .get(&id)
                    .is_some_and(|r| r.deadline == deadline);
                if due {
                    engine.dispatch(&Handle::current());
                }
            }
        });
        true
    }

    pub fn settings(&self) -> Settings {
        self.queue().settings
    }

    pub fn has_transfer_work(&self) -> bool {
        self.queue().has_transfer_work()
    }

    /// Transfers that run now, or go on by themselves after a retry delay or once
    /// the network is back. Download hours, Wi-Fi and power can take a whole day.
    pub fn has_continuing_work(&self) -> bool {
        let queue = self.queue();
        let expected = queue.conditions.map(|now| {
            if now.online != Some(false) {
                return now;
            }
            // Without any network, Wi-Fi is missing too and can return with it.
            Conditions {
                online: Some(true),
                wifi: Some(true),
                ..now
            }
        });
        queue.active_run_count() > 0
            || (!queue.settings.queue_held
                && !queue.dispatch_suspended
                && queue
                    .settings
                    .transfer_policy
                    .waiting_reason(expected)
                    .is_none()
                && !queue.waiting_indices().is_empty())
    }

    pub fn set_max_active(&self, count: usize) -> Result<Settings> {
        let settings = self.update_settings(|settings| settings.max_active = count)?;
        self.dispatch_if_running();
        Ok(settings)
    }

    pub fn set_queue_held(&self, held: bool) -> Result<Settings> {
        let settings = self.update_settings(|settings| settings.queue_held = held)?;
        if !held {
            self.dispatch_if_running();
        }
        Ok(settings)
    }

    pub fn set_speed_limit(&self, bytes_per_second: Option<u64>) -> Result<Settings> {
        self.update_settings(|settings| settings.speed_limit_bytes_per_second = bytes_per_second)
    }

    fn update_settings(&self, update: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let mut queue = self.queue();
        let before = queue.settings;
        let mut settings = before;
        update(&mut settings);
        settings.validate()?;
        if settings != before {
            self.inner.store.save_settings(settings)?;
            if settings.speed_limit_bytes_per_second != before.speed_limit_bytes_per_second {
                self.inner
                    .rate_limit
                    .set(settings.speed_limit_bytes_per_second);
            }
            queue.settings = settings;
            if settings.transfer_policy != before.transfer_policy
                || settings.speed_limit_bytes_per_second != before.speed_limit_bytes_per_second
            {
                queue.enforce_conditions();
            }
        }
        Ok(settings)
    }

    pub fn move_download(&self, id: &str, to: QueueMove) -> Result<Vec<Download>> {
        let mut queue = self.queue();
        let index = queue.index(id)?;
        queue.move_waiting(&self.inner.store, index, to)
    }

    pub fn start_queued(&self) -> Result<()> {
        let runtime = Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
        self.dispatch(&runtime);
        Ok(())
    }

    pub fn suspend_dispatch(&self) {
        self.queue().dispatch_suspended = true;
    }

    pub fn dispatch_suspended(&self) -> bool {
        self.queue().dispatch_suspended
    }

    /// Limit new dispatches to a set of jobs for this session. The durable
    /// queue order, including work saved for a later invocation, is unchanged.
    pub fn set_dispatch_scope(&self, ids: Option<&[String]>) {
        self.queue().dispatch_scope = ids.map(|ids| ids.iter().cloned().collect());
        self.dispatch_if_running();
    }

    pub fn resume_dispatch(&self) {
        self.queue().dispatch_suspended = false;
        self.dispatch_if_running();
    }

    fn dispatch_if_running(&self) {
        if let Ok(runtime) = Handle::try_current() {
            self.dispatch(&runtime);
        }
    }

    pub(super) fn dispatch(&self, runtime: &Handle) {
        let (launches, recovering) = {
            let mut queue = self.queue();
            let launches = queue.claim_waiting();
            // A timer may wake while all slots are occupied. Notify on the
            // actual launch, even if another worker frees the slot later.
            let recovering = launches
                .iter()
                .any(|(id, _)| queue.recovery.contains_key(id));
            (launches, recovering)
        };
        for (id, control) in launches {
            self.spawn(runtime, id, control);
        }
        if recovering {
            self.notify_recovery();
        }
    }

    pub(crate) async fn wait_for_transfer_budget(
        &self,
        bytes: u64,
        stop: &CancellationToken,
    ) -> Result<()> {
        self.inner.rate_limit.acquire(bytes, stop).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AddRequest;

    // Reserve a real queue slot without spawning its network task. This lets
    // the tests reproduce precise failure and cancellation races.
    async fn reserved(engine: &Engine, dir: &std::path::Path, url: String) -> (String, Control) {
        engine.set_conditions(Conditions::default()).unwrap();
        engine.set_queue_held(true).unwrap();
        engine
            .add(AddRequest {
                url,
                directory: dir.to_string_lossy().into_owned(),
                file_name: Some("file.bin".into()),
                connections: Some(1),
            })
            .await
            .unwrap();
        let mut queue = engine.queue();
        queue.settings.queue_held = false;
        queue.claim_waiting().pop().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn timer_only_retry_wakes_a_sleeping_consumer_after_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let (id, control) = reserved(&engine, root.path(), url).await;
        let mut wakes = engine.recovery_notifications();
        assert!(engine.finish_run(&id, &control, Err(Error::Timeout)));
        engine.start_queued().unwrap();
        assert_eq!(
            engine.transfer_activity(&id).unwrap().retry_in_seconds,
            Some(10)
        );
        tokio::time::advance(Duration::from_secs(9)).await;
        assert_eq!(
            engine.transfer_activity(&id).unwrap().retry_in_seconds,
            Some(1)
        );
        assert!(!wakes.has_changed().unwrap());
        assert!(!engine.has_running_transfers());
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::timeout(Duration::from_secs(1), wakes.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(engine.has_running_transfers());
        engine.cancel(&id).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn saved_progress_earns_a_fresh_set_of_retries() {
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let (id, _) = reserved(&engine, root.path(), "http://127.0.0.1:1/".into()).await;
        let interrupt = |bytes: u64, resumable: bool| {
            let control = Control::new();
            let mut queue = engine.queue();
            let index = queue.index(&id).unwrap();
            queue.record_mut(index).validator = resumable.then(|| crate::model::Validator {
                resource: "http://127.0.0.1:1/".into(),
                etag: "\"v1\"".into(),
                length: 1 << 40,
            });
            let mut run = crate::queue::Run::new(control.clone());
            // Every attempt resumes a transfer that already has saved bytes.
            run.reset_progress(&[crate::Segment {
                start: 0,
                end: 1 << 40,
                written: 1 << 30,
            }]);
            run.report(None, bytes);
            queue.running.insert(id.clone(), run);
            drop(queue);
            engine.finish_run(&id, &control, Err(Error::Network))
        };
        // A long transfer can be cut off many times. Each cut comes after new bytes were kept.
        for _ in 0..10 {
            assert!(interrupt(1 << 20, true));
            assert_eq!(
                engine.transfer_activity(&id).unwrap().retry_in_seconds,
                Some(10)
            );
        }
        // Neither silence nor bytes that have to be fetched again count as progress.
        assert!(interrupt(0, true));
        assert!(interrupt(1 << 20, false));
        assert!(!interrupt(1 << 20, false));
        assert_eq!(engine.download(&id).unwrap().state, DownloadState::Failed);
    }

    #[tokio::test(start_paused = true)]
    async fn manual_pause_invalidates_a_pending_timer_without_emitting_a_wakeup() {
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let (id, control) = reserved(&engine, root.path(), "http://127.0.0.1:1/".into()).await;
        let wake = engine.recovery_notifications();
        assert!(engine.finish_run(&id, &control, Err(Error::Network)));
        engine.pause(&id).unwrap();
        assert_eq!(
            engine.transfer_activity(&id).unwrap().retry_in_seconds,
            None
        );
        tokio::time::advance(Duration::from_secs(500)).await;
        tokio::task::yield_now().await;
        assert!(!wake.has_changed().unwrap());
        assert_eq!(engine.download(&id).unwrap().state, DownloadState::Paused);
    }

    #[tokio::test]
    async fn only_a_lost_network_counts_as_work_that_goes_on_by_itself() {
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let (id, control) = reserved(&engine, root.path(), "http://127.0.0.1:1/".into()).await;
        assert!(engine.has_continuing_work());
        let offline = Conditions {
            online: Some(false),
            wifi: Some(false),
            ..Default::default()
        };
        engine.set_conditions(offline).unwrap();
        assert!(engine.finish_run(&id, &control, Err(Error::Stopped)));
        assert!(!engine.has_running_transfers() && !engine.has_transfer_work());
        assert!(engine.has_continuing_work());

        let policy = TransferPolicy {
            wifi_only: true,
            ..Default::default()
        };
        engine.set_transfer_policy(policy).unwrap();
        assert!(engine.has_continuing_work());
        let mobile_data = Conditions {
            online: Some(true),
            ..offline
        };
        engine.set_conditions(mobile_data).unwrap();
        assert!(!engine.has_continuing_work());

        engine.set_conditions(offline).unwrap();
        let hours = TransferPolicy {
            start_minute: Some(60),
            end_minute: Some(120),
            ..Default::default()
        };
        engine.set_transfer_policy(hours).unwrap();
        assert!(!engine.has_continuing_work());

        engine
            .set_transfer_policy(TransferPolicy::default())
            .unwrap();
        assert!(engine.has_continuing_work());
        engine.set_queue_held(true).unwrap();
        assert!(!engine.has_continuing_work());
    }

    #[tokio::test]
    async fn disk_failures_during_a_policy_stop_are_terminal() {
        let root = tempfile::tempdir().unwrap();
        let engine = Engine::open(root.path().join("state")).unwrap();
        let (id, control) = reserved(&engine, root.path(), "http://127.0.0.1:1/".into()).await;
        engine
            .set_conditions(Conditions {
                online: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(control.action(), Control::DEFER);
        let error = Error::Io(std::io::Error::other("checkpoint write failed"));
        assert!(!engine.finish_run(&id, &control, Err(error)));
        let record = engine.download(&id).unwrap();
        assert_eq!(record.state, DownloadState::Failed);
        assert!(record.error.unwrap().contains("checkpoint write failed"));
        assert!(engine.queue().recovery.is_empty());
    }
}
