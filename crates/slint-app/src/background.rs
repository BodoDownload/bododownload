//! Swiping the app away on Android destroys its window, not its downloads. The queue belongs to
//! the process, and one supervisor decides when the system service has to keep that process alive.
use crate::queue::actions::pausable;
use bododownload_engine::{Conditions, DownloadErrorCode, DownloadState, Engine};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{broadcast::error::RecvError, watch};

/// Android limits the daily run time of the service. A lost network gets this long to return.
const SERVICE_WAIT: Duration = Duration::from_secs(15 * 60);
/// How often to read the network and power state while no window does.
const SAMPLE: Duration = Duration::from_secs(3);

/// What the ongoing notification says. The service only runs while there is something to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Idle,
    Downloading,
    Waiting,
}

/// The parts of Android that work without a window.
pub(crate) trait System: Send + Sync + 'static {
    /// Can block, so this runs on a blocking worker.
    fn conditions(&self) -> Conditions;
    fn show(&self, status: Status);
    fn finished(&self, title: &str, file_name: &str);
}

pub(crate) struct Background {
    engine: Engine,
    windows: watch::Sender<usize>,
}

impl Background {
    /// Call this inside the runtime of the process, with the first window already opening.
    pub(crate) fn start(engine: Engine, system: Arc<dyn System>) -> Self {
        // The next launch continues what was running when Android ended the process.
        engine.recover_interrupted();
        let (windows, changes) = watch::channel(1);
        tokio::spawn(supervise(engine.clone(), system, changes));
        Self { engine, windows }
    }

    /// Another window opens on the same queue.
    pub(crate) fn attach(&self) -> Engine {
        self.windows.send_modify(|count| *count += 1);
        self.engine.clone()
    }

    /// Android can open the next window before it destroys the last one, so count them.
    pub(crate) fn detach(&self) {
        self.windows
            .send_modify(|count| *count = count.saturating_sub(1));
    }

    /// Look at the queue now, for example because the user just added a link.
    pub(crate) fn refresh(&self) {
        self.windows.send_modify(|_| ());
    }

    /// The service used up its time for the day. That also applies to work still queued.
    pub(crate) fn pause_all(&self) {
        for download in self.engine.list().iter().filter(|d| pausable(d)) {
            if let Err(error) = self.engine.pause(&download.id) {
                eprintln!("Cannot pause {}: {error}", download.id);
            }
        }
        self.refresh();
    }
}

async fn supervise(engine: Engine, system: Arc<dyn System>, mut windows: watch::Receiver<usize>) {
    let mut ended = engine.transfer_events();
    let mut retries = engine.recovery_notifications();
    let mut idle_since = None;
    let mut shown = Status::Idle;
    // Nothing may start without a window or the service, since Android could freeze it halfway.
    let mut resting = false;
    let mut sampled = Instant::now();
    loop {
        let open = *windows.borrow_and_update() > 0;
        // An open window takes its own readings, but these can be hours old when it opens.
        if (open && resting) || (!open && shown != Status::Idle && sampled.elapsed() >= SAMPLE) {
            let reader = system.clone();
            if let Ok(now) = tokio::task::spawn_blocking(move || reader.conditions()).await {
                let _ = engine.set_conditions(now);
            }
            sampled = Instant::now();
        }
        if open && resting {
            engine.resume_dispatch();
            resting = false;
        }
        let running = engine.has_running_transfers();
        let wanted = service_wanted(
            running,
            engine.has_continuing_work(),
            &mut idle_since,
            Instant::now(),
        );
        if !open && !wanted && !resting {
            engine.suspend_dispatch();
            resting = true;
        }
        let status = match (wanted, running) {
            (false, _) => Status::Idle,
            (true, true) => Status::Downloading,
            (true, false) => Status::Waiting,
        };
        if status != shown {
            system.show(status);
            shown = status;
        }
        tokio::select! {
            changed = windows.changed() => if changed.is_err() { break },
            event = ended.recv() => match event {
                Ok(event) => {
                    let error = engine.download(&event.id).ok().and_then(|d| d.error_code);
                    if let Some(title) = title(event.state, error) {
                        system.finished(title, &event.file_name);
                    }
                }
                Err(RecvError::Lagged(_)) => (),
                Err(RecvError::Closed) => break,
            },
            retry = retries.changed() => if retry.is_err() { break },
            _ = tokio::time::sleep(Duration::from_secs(1)), if shown != Status::Idle => (),
        }
    }
}

fn title(state: DownloadState, error: Option<DownloadErrorCode>) -> Option<&'static str> {
    match (state, error) {
        (DownloadState::Completed, _) => Some("Download finished"),
        (DownloadState::Failed, Some(DownloadErrorCode::LinkRefreshRequired)) => {
            Some("Download needs a fresh link")
        }
        (DownloadState::Failed, _) => Some("Download failed"),
        _ => None,
    }
}

/// Once stopped, the service cannot start again from the background. Keep it
/// for work that goes on by itself, such as after a short network drop.
fn service_wanted(
    active: bool,
    continues: bool,
    idle_since: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if active || !continues {
        *idle_since = None;
        return active;
    }
    now.duration_since(*idle_since.get_or_insert(now)) < SERVICE_WAIT
}

#[cfg(test)]
mod tests;
