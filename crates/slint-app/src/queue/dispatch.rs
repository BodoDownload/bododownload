//! Every queue entry point goes through the same action and target checks.
use super::{actions, model, presentation, selection, Controller, PauseRequest, Result};
use crate::{platform, projection, ActionId, App, Flow, PanelId, Session};
use bododownload_engine::{DownloadState, Engine, Error, QueueEdge, QueueMove};
use slint::{ComponentHandle, Model};
use std::collections::HashSet;

impl Controller {
    pub(super) fn dispatch(&mut self, app: &App, cmd: ActionId, id: &str) -> Result<()> {
        let s = app.global::<Session>();
        // An outgoing delegate or open menu can outlive the row. Do not
        // act on a hidden transfer during the undo interval or its removal.
        if self.is_hidden(id) && !matches!(cmd, ActionId::Notify | ActionId::Undo) {
            return Ok(());
        }
        if matches!(
            cmd,
            ActionId::Tab | ActionId::ClearFilter | ActionId::Kind | ActionId::AllKinds
        ) {
            self.view.folder = None;
            s.set_folder_view("".into());
        }
        match cmd {
            ActionId::FocusFile => {
                self.anchor = Some(id.to_owned());
                s.set_focused_file(id.into());
                app.invoke_focus_queue();
            }
            ActionId::Tick | ActionId::Refresh | ActionId::Filter => (),
            ActionId::Tab | ActionId::Clear => {
                s.set_focused_file("".into());
                self.anchor = None;
                self.view.selected.clear();
            }
            ActionId::AllKinds => self.view.kinds.clear(),
            ActionId::Kind => selection::toggle(&mut self.view.kinds, vec![id.to_string()]),
            ActionId::ClearFilter => {
                self.view.kinds.clear();
                s.set_query("".into());
            }
            ActionId::Toggle => {
                self.anchor = Some(id.to_owned());
                selection::toggle(&mut self.view.selected, vec![id.to_string()]);
                selection::focus_list(app);
            }
            ActionId::Range => {
                self.select_range(id)?;
                selection::focus_list(app);
            }
            ActionId::SelectAll => {
                // Keep the focus on a button that was pressed with the keyboard.
                if !app.global::<Flow>().get_keyboard() {
                    selection::focus_list(app);
                }
                self.view.selected = self.rows.iter().map(|row| row.id.to_string()).collect();
            }
            ActionId::Menu => {
                let rows: Vec<_> = self.rows.iter().collect();
                let item = rows
                    .iter()
                    .find(|row| row.id == id)
                    .ok_or("Download unavailable")?;
                s.set_commands(model(presentation::actions(
                    item,
                    &rows,
                    app.global::<Flow>().get_phone(),
                    platform::MOBILE,
                    self.engine.can_replace_link(id),
                )));
                s.set_detail(item.clone());
                s.invoke_show(PanelId::Actions);
            }
            ActionId::SelectBatch => {
                let members = self.engine.batch_members(id);
                self.view.selected = self
                    .rows
                    .iter()
                    .filter(|r| members.iter().any(|id| id == r.id.as_str()))
                    .map(|r| r.id.to_string())
                    .collect();
                s.invoke_close_panel();
            }
            ActionId::Details | ActionId::Fresh => {
                let members = self.engine.batch_members(id);
                s.set_batch_count(if members.len() > 1 {
                    self.rows
                        .iter()
                        .filter(|r| members.iter().any(|id| id == r.id.as_str()))
                        .count() as i32
                } else {
                    0
                });
                let d = self.engine.download(id)?;
                if cmd == ActionId::Fresh && !actions::can_refresh(&d) {
                    return Ok(());
                }
                s.set_detail(projection::transfer(&d, self.view.selected.contains(id)));
                if cmd == ActionId::Fresh {
                    s.set_replacement_link("".into());
                    s.invoke_show(PanelId::FreshLink);
                } else {
                    s.invoke_show(PanelId::Details);
                }
            }
            ActionId::Copy => {
                app.invoke_copy_link(self.engine.download(id)?.url.into());
                self.notify(app, "Link copied");
            }
            ActionId::Limit => {
                self.engine.set_max_active(id.parse()?)?;
            }
            ActionId::SetConnections => {
                if s.get_opened()
                    && s.get_panel() == PanelId::Details
                    && s.get_detail().id == id
                    && actions::can_set_connections(&self.engine.download(id)?)
                {
                    let n = usize::try_from(s.get_detail_override())?;
                    self.engine
                        .set_connection_override(id, (n != 0).then_some(n))?;
                }
            }
            ActionId::Speed => {
                let n: f64 = id.trim().replace(',', ".").parse()?;
                if !n.is_finite() || n < 0. {
                    return Err("Enter a speed limit in MB/s.".into());
                }
                let tenths = (n.min(100_000.) * 10.).round() as u64;
                self.engine
                    .set_speed_limit((tenths > 0).then_some(tenths * 100_000))?;
            }
            ActionId::Hold => {
                self.engine
                    .set_queue_held(!self.engine.settings().queue_held)?;
            }
            ActionId::Front | ActionId::Back => {
                self.engine.move_download(
                    id,
                    QueueMove::Edge(if cmd == ActionId::Front {
                        QueueEdge::Front
                    } else {
                        QueueEdge::Back
                    }),
                )?;
            }
            ActionId::SystemPause => {
                // Android's service deadline also applies to work still queued.
                for (_, target) in actions::targets(
                    ActionId::PauseAll,
                    &self.engine.list(),
                    &self.view.selected,
                    &self.locked(&s),
                ) {
                    match self.engine.pause(target) {
                        Ok(_) | Err(Error::InvalidState(_)) => (),
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            ActionId::Relocate =>
            {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                if super::files::can_relocate(&s, &self.engine, id) {
                    self.relocate(app, id)?;
                }
            }
            ActionId::ConfirmPause => {
                if s.get_opened() && s.get_panel() == PanelId::ConfirmPause {
                    let request = std::mem::take(&mut self.pausing);
                    s.invoke_dismiss();
                    self.request_pause(app, request)?;
                }
            }
            ActionId::Pause => self.request_pause(
                app,
                PauseRequest {
                    targets: vec![id.into()],
                    ..Default::default()
                },
            )?,
            ActionId::Resume | ActionId::Retry => {
                let current = self.engine.download(id)?;
                if current.state == DownloadState::Pausing {
                    return Err(Error::StillStopping.into());
                }
                if actions::accepts(cmd, actions::primary(&current)) {
                    execute(&self.engine, cmd, id)?;
                }
            }
            ActionId::ResumePaused
            | ActionId::PauseAll
            | ActionId::PauseSelected
            | ActionId::ResumeSelected
            | ActionId::ToggleBulk => {
                let items = self.engine.list();
                let locked = self.locked(&s);
                let mut pausing = vec![];
                let mut resumed = false;
                let mut failed = HashSet::new();
                let mut failure = None;
                for (action, target) in actions::targets(cmd, &items, &self.view.selected, &locked)
                {
                    if action == ActionId::Pause {
                        pausing.push(target.to_owned());
                        continue;
                    }
                    match self.engine.resume(target) {
                        Ok(_) => resumed = true,
                        Err(Error::InvalidState(_)) => (),
                        Err(error) => {
                            failed.insert(target.to_owned());
                            failure = Some(error);
                        }
                    }
                }
                if !pausing.is_empty() {
                    self.request_pause(
                        app,
                        PauseRequest {
                            targets: pausing,
                            bulk: true,
                            ..Default::default()
                        },
                    )?;
                } else if resumed {
                    // Keep the others selected for another try.
                    self.view.selected.retain(|id| failed.contains(id));
                }
                if let Some(error) = failure {
                    return Err(error.into());
                }
            }
            ActionId::Delete => self.request_removal(app, Some(id))?,
            ActionId::DeleteSelected => self.request_removal(app, None)?,
            ActionId::Confirm => {
                self.preferences.save(app)?;
                self.remove_later(app)?;
            }
            ActionId::Commit => self.commit_removal(app),
            ActionId::Undo => self.undo_removal(app, id),
            ActionId::Open | ActionId::Reveal => self.open_file(app, cmd, id)?,
            ActionId::DragFile => {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                {
                    let ids = actions::drag_targets(
                        id,
                        self.rows.iter(),
                        &self.view.selected,
                        &self.locked(&s),
                    );
                    if !ids.is_empty() && s.get_file_drag_id() == id {
                        self.file_drag.begin(app, self.engine.clone(), id, ids)?;
                    }
                }
            }
            ActionId::Browse => {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                super::files::browse(app)?;
            }
            ActionId::Notify => self.notify(app, id),
            ActionId::None => (),
        }
        Ok(())
    }

    fn request_pause(&mut self, app: &App, mut request: PauseRequest) -> Result<()> {
        let s = app.global::<Session>();
        request.targets.retain(|id| {
            !self.is_hidden(id)
                && self
                    .engine
                    .download(id)
                    .is_ok_and(|d| actions::pausable(&d))
        });
        // A queued item can have received its first bytes while the dialog was open.
        // Consent only covers the transfers counted by that dialog.
        let mut risk: HashSet<_> = request
            .targets
            .iter()
            .filter(|id| {
                self.engine
                    .transfer_activity(id)
                    .is_ok_and(|a| a.pause_would_restart)
            })
            .cloned()
            .collect();
        if risk.is_subset(&request.warned) {
            risk.clear();
            for id in &request.targets {
                match self.engine.pause_checked(id, request.warned.contains(id)) {
                    Ok(_) | Err(Error::InvalidState(_)) => (),
                    Err(Error::PauseWouldRestart) => {
                        risk.insert(id.clone());
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if !risk.is_empty() {
            s.set_restart_count(risk.len() as i32);
            request.warned = risk;
            self.pausing = request;
            s.invoke_show(PanelId::ConfirmPause);
            if !app.window().is_visible() {
                app.show()?;
            }
            app.window().set_minimized(false);
        } else if request.bulk {
            self.view.selected.clear();
        }
        Ok(())
    }
}

fn execute(engine: &Engine, action: ActionId, id: &str) -> Result<()> {
    match action {
        ActionId::Resume | ActionId::Retry => engine.resume(id)?,
        _ => return Err("Invalid transfer operation.".into()),
    };
    Ok(())
}
