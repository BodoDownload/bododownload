//! Keyboard ranges and pointer selection operate on the visible row order.
use super::{Controller, Result};
use crate::{projection, ActionId, App, Flow, SelectionPhase, Session, TransferGroup};
use slint::{ComponentHandle, Model};
use std::{cell::RefCell, collections::HashSet, rc::Rc};

pub(super) fn toggle(set: &mut HashSet<String>, ids: Vec<String>) {
    if ids.iter().all(|id| set.contains(id)) {
        for id in ids {
            set.remove(&id);
        }
    } else {
        set.extend(ids);
    }
}

impl Controller {
    pub(super) fn toggle_rows(&mut self, group: Option<TransferGroup>) {
        let ids = self
            .rows
            .iter()
            .filter(|row| group.is_none_or(|target| row.group == target))
            .map(|row| row.id.to_string())
            .collect();
        toggle(&mut self.view.selected, ids);
    }

    pub(super) fn select_range(&mut self, id: &str) -> Result<()> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        if !self.view.ready {
            rows.sort_by(|a, b| a.top.total_cmp(&b.top));
        }
        let end = rows
            .iter()
            .position(|r| r.id == id)
            .ok_or("Download unavailable")?;
        let start = self
            .anchor
            .as_deref()
            .and_then(|anchor| rows.iter().position(|r| r.id == anchor))
            .unwrap_or(end);
        self.view.selected.extend(
            rows[start.min(end)..=start.max(end)]
                .iter()
                .map(|r| r.id.to_string()),
        );
        if self.anchor.is_none() {
            self.anchor = Some(id.to_owned());
        }
        Ok(())
    }
}

pub(super) fn connect(app: &App, controller: Rc<RefCell<Controller>>) {
    let weak = app.as_weak();
    let s = app.global::<Session>();
    let state = controller.clone();
    s.on_select_group(move |group| {
        let Some(app) = weak.upgrade() else { return };
        let mut ctrl = state.borrow_mut();
        ctrl.toggle_rows(Some(group));
        ctrl.sync(&app, Some(ActionId::Refresh));
    });
    let weak = app.as_weak();
    s.on_select_box(move |event, from, to, additive, id| {
        let Some(app) = weak.upgrade() else { return };
        let mut ctrl = controller.borrow_mut();
        let next = match event {
            SelectionPhase::Begin => {
                ctrl.drag_base = Some(ctrl.view.selected.clone());
                return;
            }
            SelectionPhase::Cancel => {
                let Some(original) = ctrl.drag_base.take() else {
                    return;
                };
                original
            }
            SelectionPhase::Move => {
                let Some(base) = &ctrl.drag_base else { return };
                let mut set = if additive {
                    base.clone()
                } else {
                    HashSet::new()
                };
                let remove = !id.is_empty() && base.contains(id.as_str());
                let phone = app.global::<Flow>().get_phone();
                let height = if ctrl.view.ready {
                    projection::metrics::FILE_ROW
                } else if phone {
                    projection::metrics::PHONE_TRANSFER
                } else {
                    projection::metrics::TRANSFER
                };
                for (i, row) in ctrl.rows.iter().enumerate() {
                    let top = if ctrl.view.ready {
                        height * i as f32
                    } else if phone {
                        row.phone_top
                    } else {
                        row.top
                    };
                    if (top < from.max(to) && top + height > from.min(to)) || row.id == id {
                        if remove {
                            set.remove(row.id.as_str());
                        } else {
                            set.insert(row.id.to_string());
                        }
                    }
                }
                set
            }
            SelectionPhase::End => {
                ctrl.drag_base = None;
                return;
            }
        };
        if next != ctrl.view.selected {
            ctrl.view.selected = next;
            ctrl.sync(&app, Some(ActionId::Refresh));
        }
    });
}
