//! A confirmed removal can be undone until timeout or explicit quit.
use super::{actions, Controller, Result};
use crate::{platform, projection, ActionId, App, PanelId, Session};
use bododownload_engine::{DownloadState as State, Engine, Error, QueueMove};
use slint::ComponentHandle;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

/// A download that Undo starts again. It goes back in front of the waiting
/// downloads from `next` on.
pub(super) struct Restart {
    pub(super) id: String,
    waiting: Rc<Vec<String>>,
    next: usize,
}

#[derive(Default)]
pub(super) struct Removal {
    pub(super) ids: HashSet<String>,
    resume: Vec<Restart>,
    files: bool,
}

/// Removals that can no longer be undone. Their rows stay hidden while a worker
/// finishes them, because many files or a slow disk can take a long time.
#[derive(Default)]
pub(super) struct Cleanup {
    /// The value tells whether the files go too.
    ids: HashMap<String, bool>,
    results: Option<mpsc::Receiver<(String, bododownload_engine::Result<()>)>>,
}

impl Removal {
    pub(super) fn verb(&self) -> &'static str {
        if self.files {
            "Deleted"
        } else {
            "Removed"
        }
    }
}

impl Controller {
    pub(super) fn is_hidden(&self, id: &str) -> bool {
        self.pending.ids.contains(id) || self.cleanup.ids.contains_key(id)
    }

    pub(super) fn is_cleaning_up(&self) -> bool {
        !self.cleanup.ids.is_empty()
    }

    /// Bulk actions skip hidden rows and downloads whose file is moving or being sent.
    pub(super) fn locked(&self, s: &Session) -> HashSet<String> {
        self.pending
            .ids
            .iter()
            .chain(self.cleanup.ids.keys())
            .cloned()
            .chain([s.get_moving().to_string(), s.get_sending().to_string()])
            .collect()
    }

    pub(super) fn request_removal(&mut self, app: &App, id: Option<&str>) -> Result<()> {
        let s = app.global::<Session>();
        self.deleting = match id {
            Some("") => return Ok(()),
            Some(id) => vec![id.to_owned()],
            None => self.view.selected.iter().cloned().collect(),
        };
        if self.deleting.is_empty() {
            return Ok(());
        }
        let (moving, sending) = (s.get_moving(), s.get_sending());
        self.deleting.retain(|id| moving != id.as_str());
        if self.deleting.is_empty() {
            return Err("Wait for the download to move first.".into());
        }
        // Stop sending is in the Details of this download, so its row has to stay.
        self.deleting.retain(|id| sending != id.as_str());
        if self.deleting.is_empty() {
            return Err("Stop sending this download first.".into());
        }
        if self.deleting.len() == 1 {
            s.set_detail(projection::transfer(
                &self.engine.download(&self.deleting[0])?,
                false,
            ));
        }
        s.set_deleting(self.deleting.len() as i32);
        s.set_undo_restarts(
            self.deleting
                .iter()
                .filter(|id| {
                    self.engine
                        .transfer_activity(id)
                        .is_ok_and(|a| a.pause_would_restart)
                })
                .count() as i32,
        );
        if platform::MOBILE {
            s.set_delete_files(false);
        }
        s.invoke_show(PanelId::ConfirmRemoval);
        Ok(())
    }

    /// Undo the whole removal, or only one download when its link was added again.
    pub(super) fn undo_removal(&mut self, app: &App, id: &str) {
        if !id.is_empty() {
            if !self.pending.ids.remove(id) {
                return;
            }
            if let Some(i) = self.pending.resume.iter().position(|item| item.id == id) {
                self.restoring.push(self.pending.resume.remove(i));
            }
            if !self.pending.ids.is_empty() {
                self.announce_removal(app);
                return;
            }
        }
        self.undo.stop();
        app.global::<Session>().invoke_clear_notice();
        let pending = std::mem::take(&mut self.pending);
        self.restoring.extend(pending.resume);
    }

    /// A resumed download starts at the end of the queue. Give it its place back.
    pub(super) fn return_to_place(&self, item: &Restart) {
        let waiting = self.waiting();
        let place = item.waiting[item.next..]
            .iter()
            .find_map(|next| waiting.iter().position(|id| id == next));
        if let Some(place) = place {
            // It may be running already.
            let _ = self.engine.move_download(&item.id, QueueMove::Index(place));
        }
    }

    fn waiting(&self) -> Vec<String> {
        self.engine
            .list()
            .into_iter()
            .filter(|d| d.state == State::Queued)
            .map(|d| d.id)
            .collect()
    }

    fn announce_removal(&self, app: &App) {
        let count = self.pending.ids.len();
        app.global::<Session>().invoke_announce(
            format!(
                "{} {count} download{}",
                self.pending.verb(),
                if count == 1 { "" } else { "s" }
            )
            .into(),
            true,
        );
    }

    pub(super) fn commit_removal(&mut self, app: &App) {
        self.undo.stop();
        let s = app.global::<Session>();
        if s.get_undo() {
            s.invoke_clear_notice();
        }
        let Removal { ids, files, .. } = std::mem::take(&mut self.pending);
        self.cleanup
            .ids
            .extend(ids.into_iter().map(|id| (id, files)));
        self.start_cleanup(app);
    }

    /// Remove what is left, unless a worker is already at it.
    pub(super) fn start_cleanup(&mut self, app: &App) {
        if self.cleanup.ids.is_empty() || self.cleanup.results.is_some() {
            return;
        }
        let batch = self.cleanup.ids.clone();
        let (send, results) = mpsc::channel();
        self.cleanup.results = Some(results);
        let engine = self.engine.clone();
        let weak = app.as_weak();
        let work = move || {
            for (id, files) in batch {
                let result = remove(&engine, &id, files);
                if send.send((id, result)).is_err() {
                    return;
                }
            }
            // The refresh has to see that this worker is done.
            drop(send);
            let _ = weak.upgrade_in_event_loop(|app| {
                app.global::<Session>()
                    .invoke_act(ActionId::Refresh, "".into());
            });
        };
        // Android reaches published files through the activity of this thread.
        #[cfg(target_os = "android")]
        work();
        #[cfg(not(target_os = "android"))]
        tokio::task::spawn_blocking(work);
    }

    /// Forget finished removals. A row whose removal failed shows up again. A
    /// download that is still stopping stays hidden until a later attempt.
    pub(super) fn collect_cleanup(&mut self) -> Option<Error> {
        let Cleanup { ids, results } = &mut self.cleanup;
        let mut failure = None;
        while let Some(receiver) = results.as_ref() {
            match receiver.try_recv() {
                Ok((
                    _,
                    Err(
                        Error::StillStopping
                        | Error::InvalidState(State::Pausing | State::Finalizing),
                    ),
                )) => (),
                Ok((id, result)) => {
                    ids.remove(&id);
                    failure = match result {
                        Ok(_) | Err(Error::NotFound) => failure,
                        Err(error) => Some(error),
                    };
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => *results = None,
            }
        }
        failure
    }

    pub(super) fn remove_later(&mut self, app: &App) -> Result<()> {
        self.commit_removal(app);
        let waiting = Rc::new(self.waiting());
        let s = app.global::<Session>();
        let mut pending = Removal {
            files: s.get_delete_files(),
            ..Default::default()
        };
        for id in self.deleting.drain(..) {
            if let Ok(d) = self.engine.download(&id) {
                if actions::pausable(&d) {
                    if self.engine.pause(&id).is_err() {
                        continue;
                    }
                    // A running download was ahead of every waiting one.
                    let next = waiting
                        .iter()
                        .position(|other| *other == id)
                        .map_or(0, |i| i + 1);
                    pending.resume.push(Restart {
                        id: id.clone(),
                        waiting: waiting.clone(),
                        next,
                    });
                } else if !matches!(
                    d.state,
                    State::Paused | State::Failed | State::Completed | State::Canceled
                ) {
                    continue;
                }
                pending.ids.insert(id);
            }
        }
        if pending.ids.is_empty() {
            return Err("Wait for the download to stop first.".into());
        }
        s.invoke_dismiss();
        self.view.selected.clear();
        self.toast.stop();
        self.pending = pending;
        self.announce_removal(app);
        let weak = app.as_weak();
        self.undo.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(10),
            move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<Session>()
                        .invoke_act(ActionId::Commit, "".into());
                }
            },
        );
        Ok(())
    }
}

fn remove(engine: &Engine, id: &str, files: bool) -> bododownload_engine::Result<()> {
    #[cfg(target_os = "android")]
    {
        crate::android::remove(engine, id, files)
    }
    #[cfg(not(target_os = "android"))]
    {
        if files {
            engine.trash(id, platform::trash)
        } else {
            engine.remove(id)
        }
    }
}
