use crate::{Download, Engine, Error, Result};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

const MAX_ACTIVE: usize = 20;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub max_active: usize,
    pub queue_held: bool,
    pub speed_limit_bytes_per_second: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_active: 3,
            queue_held: false,
            speed_limit_bytes_per_second: None,
        }
    }
}

impl Settings {
    pub(crate) fn validate(self) -> Result<Self> {
        if !(1..=MAX_ACTIVE).contains(&self.max_active) {
            return Err(Error::InvalidActiveCount);
        }
        if self.speed_limit_bytes_per_second == Some(0) {
            return Err(Error::InvalidSpeedLimit);
        }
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
    pub fn settings(&self) -> Settings {
        self.queue().settings
    }

    pub fn has_transfer_work(&self) -> bool {
        self.queue().has_transfer_work()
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
        let launches = self.queue().claim_waiting();
        for (id, control) in launches {
            self.spawn(runtime, id, control);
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
