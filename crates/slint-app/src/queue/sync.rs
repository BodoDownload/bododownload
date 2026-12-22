//! Project an engine snapshot into live models without replacing row identities.
use super::{actions::Selection, model, Controller};
use crate::{models, projection, ActionId, App, PanelId, Session, Transfer, TransferStatus};
use bododownload_engine::DownloadState as State;
use slint::{ComponentHandle, Model, ModelRc};
use std::{collections::HashSet, time::Duration};

impl Controller {
    pub(super) fn notify(&self, app: &App, message: &str) {
        let s = app.global::<Session>();
        if s.get_undo() {
            let action = self.pending.verb();
            s.invoke_announce(
                format!("{message} · {action} {}", self.pending.ids.len()).into(),
                true,
            );
            return;
        }
        s.invoke_announce(message.into(), false);
        let weak = app.as_weak();
        self.toast.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(5),
            move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<Session>().invoke_clear_notice();
                }
            },
        );
    }

    // Preserve the repeater instance of a row when its engine state changes.
    // The top coordinates move independently of the order in the model.
    fn update_rows(&self, app: &App, mut next: Vec<Transfer>, quiet: bool) {
        let s = app.global::<Session>();
        if self.view.ready || quiet {
            s.set_quiet(true);
            s.set_leaving(ModelRc::default());
            models::reconcile(&self.rows, next, |a, b| a.id == b.id);
            return;
        }
        let mut indices: std::collections::HashMap<_, _> = next
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id.clone(), i))
            .collect();
        let mut retained = HashSet::new();
        let mut removed = Vec::new();
        let mut updates = Vec::new();
        let mut moves = 0;
        for (i, old) in self.rows.iter().enumerate() {
            if let Some(index) = indices.remove(&old.id) {
                let row = &mut next[index];
                retained.insert(index);
                moves += usize::from(row.group != old.group);
                if row.status == TransferStatus::Completed
                    && old.status != TransferStatus::Completed
                {
                    row.landed = true;
                }
                if *row != old {
                    updates.push((i, row.clone()));
                }
            } else {
                removed.push(i);
            }
        }
        s.set_quiet(moves + removed.len() + indices.len() > 3);
        if s.get_quiet() {
            s.set_leaving(ModelRc::default());
        } else if !removed.is_empty() {
            s.set_leaving(model(
                removed
                    .iter()
                    .filter_map(|&i| self.rows.row_data(i))
                    .collect(),
            ));
        } else if !indices.is_empty() && s.get_leaving().iter().any(|r| indices.contains_key(&r.id))
        {
            s.set_leaving(ModelRc::default());
        }
        for (i, row) in updates {
            self.rows.set_row_data(i, row);
        }
        for i in removed.into_iter().rev() {
            self.rows.remove(i);
        }
        for (i, row) in next.into_iter().enumerate() {
            if !retained.contains(&i) {
                self.rows.push(row);
            }
        }
    }

    pub(super) fn sync(&mut self, app: &App, action: Option<ActionId>) {
        let s = app.global::<Session>();
        if let Some(error) = self.collect_cleanup() {
            s.set_removal_failed(true);
            self.notify(app, &error.to_string());
        }
        if action == Some(ActionId::Tick) {
            self.start_cleanup(app);
        }
        // Undo can run while an active transfer is flushing its checkpoint.
        for item in std::mem::take(&mut self.restoring) {
            if self.is_hidden(&item.id) {
                continue;
            }
            match self.engine.resume(&item.id) {
                Err(bododownload_engine::Error::StillStopping) => self.restoring.push(item),
                Err(bododownload_engine::Error::InvalidState(State::Completed)) => (),
                Err(error) => self.notify(app, &error.to_string()),
                Ok(_) => self.return_to_place(&item),
            }
        }
        let mut items = self.engine.list();
        items.retain(|d| !self.is_hidden(&d.id));
        self.view.ready = s.get_ready();
        self.view.query = s.get_query().to_string();
        self.view.sort = s.get_sort().to_string();
        self.view.descending = s.get_descending();
        let settings = self.engine.settings();
        let mut page = projection::project(&items, settings, &self.view);
        let mut countdown = false;
        let (moving, sending) = (s.get_moving(), s.get_sending());
        for row in &mut page.rows {
            if row.id == moving || row.id == sending {
                row.feedback = if row.id == moving {
                    "Moving…"
                } else {
                    "Sending…"
                }
                .into();
                row.primary = ActionId::None;
            }
            if matches!(
                row.status,
                TransferStatus::Queued | TransferStatus::Downloading
            ) {
                if let Ok(activity) = self.engine.transfer_activity(&row.id) {
                    countdown |= activity.retry_in_seconds.is_some();
                    feedback(row, activity);
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            let wanted = service_wanted(
                page.active > 0,
                self.engine.has_continuing_work(),
                &mut self.idle_since,
                std::time::Instant::now(),
            );
            // Android refuses a start from the background. Ask again on every refresh.
            if self.service != wanted || matches!(action, None | Some(ActionId::Refresh)) {
                self.service = wanted;
                crate::android::dispatch("active", if wanted { "yes" } else { "no" });
            }
        }
        #[cfg(windows)]
        crate::windows::refresh(&self.engine);
        s.set_limit(settings.max_active as i32);
        s.set_speed_limit(
            settings.speed_limit_bytes_per_second.unwrap_or_default() as f32 / 1_000_000.,
        );
        s.set_held(settings.queue_held);
        s.set_total(items.len() as i32);
        s.set_active(page.active);
        s.set_complete(page.complete);
        if !self.view.selected.is_empty() {
            let visible: HashSet<_> = page.rows.iter().map(|d| d.id.as_str()).collect();
            self.view
                .selected
                .retain(|id| visible.contains(id.as_str()));
        }
        if !s.get_focused_file().is_empty()
            && (!self.view.selected.is_empty()
                || !page.rows.iter().any(|row| {
                    row.id == s.get_focused_file() && row.status == TransferStatus::Completed
                }))
        {
            s.set_focused_file("".into());
        }
        let selected = Selection::from_rows(&page.rows);
        s.set_chosen(selected.count as i32);
        s.set_selected_pause(selected.pause > 0);
        s.set_selected_resume(selected.resume > 0);
        s.set_pausable(page.can_pause);
        s.set_resumable(page.can_resume);
        s.set_headline(page.headline.into());
        s.set_headline_em(page.em);
        s.set_waiting(self.engine.waiting_reason().unwrap_or_default().into());
        s.set_clock(page.clock.into());
        s.set_rate(page.rate.into());
        s.set_unit(page.unit.into());
        s.set_left(page.left.into());
        s.set_unfinished_left(page.unfinished_left.into());
        s.set_ready_size(projection::units(page.ready_bytes).into());
        models::update(
            s.get_bars(),
            page.bars,
            |a, b| a.id == b.id,
            |m| s.set_bars(m),
        );
        models::update(
            s.get_groups(),
            page.sections,
            |a, b| a.group == b.group,
            |m| s.set_groups(m),
        );
        s.set_filtered(self.view.folder.is_some() || !self.view.kinds.is_empty());
        models::update(
            s.get_filters(),
            page.filters,
            |a, b| a.category == b.category,
            |m| s.set_filters(m),
        );
        s.set_list_height(page.height);
        s.set_phone_height(page.phone_height);
        self.update_rows(
            app,
            page.rows,
            matches!(action, None | Some(ActionId::Tab | ActionId::Filter)),
        );
        app.invoke_reindex_rows(true);
        if s.get_opened() && s.get_panel() == PanelId::Details {
            if let Some(d) = items.iter().find(|d| d.id == s.get_detail().id.as_str()) {
                let mut detail = projection::transfer(d, self.view.selected.contains(&d.id));
                let activity = self.engine.transfer_activity(&d.id).unwrap_or_default();
                feedback(&mut detail, activity);
                s.set_can_relocate(super::actions::can_relocate(activity));
                s.set_can_handoff(activity.can_handoff);
                s.set_can_refresh(
                    super::actions::can_refresh(d) && self.engine.can_replace_link(&d.id),
                );
                s.set_integrity(
                    if activity.verified_bytes.is_some() {
                        "Verifying…"
                    } else if activity.has_checksum && d.state == State::Completed {
                        "Verified"
                    } else if activity.has_checksum {
                        "Required"
                    } else {
                        ""
                    }
                    .into(),
                );
                s.set_detail(detail);
                s.set_detail_override(
                    self.engine
                        .connection_override(&d.id)
                        .ok()
                        .flatten()
                        .unwrap_or(0) as i32,
                );
                models::update(
                    s.get_coverage(),
                    projection::coverage(d),
                    |_, _| true,
                    |m| s.set_coverage(m),
                );
            } else {
                s.invoke_dismiss();
            }
        }
        if page.active == 0 {
            self.history.clear();
            if s.get_history().row_count() > 0 {
                s.set_history(ModelRc::default());
            }
        } else if action == Some(ActionId::Tick) || action.is_none() {
            self.history.push_back(page.speed);
            if self.history.len() > 40 {
                self.history.pop_front();
            }
            let lo = *self.history.iter().min().unwrap();
            let hi = *self.history.iter().max().unwrap();
            let points = if hi as f64 > lo as f64 * 1.05 && page.active > 0 {
                self.history
                    .iter()
                    .map(|v| (v - lo) as f32 / (hi - lo) as f32)
                    .collect()
            } else {
                Vec::new()
            };
            models::update(s.get_history(), points, |_, _| true, |m| s.set_history(m));
        }
        // The service has a time limit while nothing runs.
        #[cfg(target_os = "android")]
        let serving = self.service;
        #[cfg(not(target_os = "android"))]
        let serving = false;
        if countdown
            || serving
            || page.active > 0
            || self.engine.has_running_transfers()
            || !self.restoring.is_empty()
            || self.is_cleaning_up()
        {
            if !self.tick.running() {
                let weak = app.as_weak();
                self.tick.start(
                    slint::TimerMode::Repeated,
                    Duration::from_secs(1),
                    move || {
                        if let Some(app) = weak.upgrade() {
                            app.global::<Session>()
                                .invoke_act(crate::ActionId::Tick, "".into());
                        }
                    },
                );
            }
        } else {
            self.tick.stop();
        }
    }
}

/// Android limits the daily run time of the service. A lost network gets this long to return.
#[cfg(any(target_os = "android", test))]
const SERVICE_WAIT: Duration = Duration::from_secs(15 * 60);

/// Once stopped, the service cannot start again from the background. Keep it
/// for work that goes on by itself, such as after a short network drop.
#[cfg(any(target_os = "android", test))]
fn service_wanted(
    active: bool,
    continues: bool,
    idle_since: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    if active || !continues {
        *idle_since = None;
        return active;
    }
    now.duration_since(*idle_since.get_or_insert(now)) < SERVICE_WAIT
}

fn feedback(row: &mut Transfer, activity: bododownload_engine::TransferActivity) {
    if let Some(seconds) = activity.retry_in_seconds {
        row.feedback = format!("Retry in {seconds}s").into();
        row.state = "Network interrupted".into();
    } else if let Some(bytes) = activity.verified_bytes {
        row.feedback = format!("Verifying {}", projection::units(bytes)).into();
        row.state = "Verifying".into();
        row.rate = "".into();
        row.remaining = "".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn the_background_service_survives_a_short_network_drop() {
        let start = Instant::now();
        let mut idle = None;
        assert!(service_wanted(true, true, &mut idle, start));
        assert!(service_wanted(false, true, &mut idle, start));
        let end = start + SERVICE_WAIT;
        let last = end - Duration::from_secs(1);
        assert!(service_wanted(false, true, &mut idle, last));
        assert!(!service_wanted(false, true, &mut idle, end));
        // A download that ran again earns another wait.
        assert!(service_wanted(true, true, &mut idle, end));
        assert!(service_wanted(false, true, &mut idle, end));
        // Paused and finished downloads need no service.
        assert!(!service_wanted(false, false, &mut idle, end));
    }
}
