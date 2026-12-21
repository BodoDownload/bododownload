//! A confirmed removal can be undone until timeout or explicit quit.
use super::{actions, Controller, Result};
use crate::{platform, projection, App, PanelId, Session};
use bododownload_engine::DownloadState as State;
use slint::ComponentHandle;
use std::{collections::HashSet, time::Duration};

#[derive(Default)]
pub(super) struct Removal {
    pub(super) ids: HashSet<String>,
    pub(super) resume: Vec<String>,
    files: bool,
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
        if self.deleting.len() == 1 {
            s.set_detail(projection::transfer(
                &self.engine.download(&self.deleting[0])?,
                false,
            ));
        }
        s.set_deleting(self.deleting.len() as i32);
        if platform::MOBILE {
            s.set_delete_files(false);
        }
        s.invoke_show(PanelId::ConfirmRemoval);
        Ok(())
    }

    pub(super) fn undo_removal(&mut self, app: &App) {
        self.undo.stop();
        app.global::<Session>().invoke_clear_notice();
        let pending = std::mem::take(&mut self.pending);
        self.restoring.extend(pending.resume);
    }

    pub(super) fn commit_removal(&mut self, app: &App) -> Result<()> {
        self.undo.stop();
        let s = app.global::<Session>();
        if s.get_undo() {
            s.invoke_clear_notice();
        }
        let pending = std::mem::take(&mut self.pending);
        let mut failure = None;
        for id in pending.ids {
            #[cfg(target_os = "android")]
            let result = crate::android::remove(&self.engine, &id, pending.files);
            #[cfg(not(target_os = "android"))]
            let result = if pending.files {
                self.engine.trash(&id, crate::platform::trash)
            } else {
                self.engine.remove(&id)
            };
            if let Err(error) = result {
                failure = Some(error);
            }
        }
        if let Some(error) = failure {
            return Err(error.into());
        }
        Ok(())
    }

    pub(super) fn remove_later(&mut self, app: &App) -> Result<()> {
        self.commit_removal(app)?;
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
                    pending.resume.push(id.clone());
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
        let count = pending.ids.len();
        s.invoke_announce(
            format!(
                "{} {count} download{}",
                pending.verb(),
                if count == 1 { "" } else { "s" }
            )
            .into(),
            true,
        );
        self.pending = pending;
        let weak = app.as_weak();
        self.undo.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(10),
            move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<Session>()
                        .invoke_act(crate::ActionId::Commit, "".into());
                }
            },
        );
        Ok(())
    }
}
