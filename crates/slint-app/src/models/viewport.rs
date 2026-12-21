//! Keep each visible delegate attached to its transfer while the viewport moves.
//! Queue delegates deliberately stay in insertion order as transfers move between
//! groups, so the scroll index is separate from their model order.
use crate::{App, Flow, ProgressSegment, Session, Transfer, TransferStatus};
use slint::{ComponentHandle, Model, VecModel};
use std::{cell::RefCell, rc::Rc};

const MARGIN: f32 = 256.;
const MAX_HEIGHT: f32 = 72.;

#[derive(Clone, Copy)]
struct Position {
    index: usize,
    desktop: f32,
    phone: f32,
}

impl Position {
    fn y(self, phone: bool) -> f32 {
        if phone {
            self.phone
        } else {
            self.desktop
        }
    }
}

#[derive(Default)]
struct Window {
    positions: Vec<Position>,
    shown: Rc<VecModel<Transfer>>,
    visible: Vec<usize>,
    meter_limit: usize,
    meter: Rc<VecModel<ProgressSegment>>,
}

impl Window {
    fn index(&mut self, source: &VecModel<Transfer>) {
        self.positions.clear();
        self.positions
            .extend(source.iter().enumerate().map(|(index, row)| Position {
                index,
                desktop: row.top,
                phone: row.phone_top,
            }));
        // Both layouts use the same group and row ordering.
        self.positions
            .sort_unstable_by(|a, b| a.desktop.total_cmp(&b.desktop));
    }

    fn render(
        &mut self,
        source: &VecModel<Transfer>,
        refresh: bool,
        viewport: std::ops::Range<f32>,
        phone: bool,
        anchor: Option<f32>,
        swiped: &str,
    ) {
        if refresh {
            self.index(source);
        }
        let before = |y: f32| self.positions.partition_point(|p| p.y(phone) < y);
        let from = before(viewport.start - MARGIN - MAX_HEIGHT);
        let to = before(viewport.end + MARGIN);
        let mut indices = self.positions[from..to]
            .iter()
            .map(|p| p.index)
            .collect::<Vec<_>>();
        // Do not unmount the touch target while it holds pointer capture.
        if let Some(y) = anchor {
            if let Some(p) = before(y + 1.)
                .checked_sub(1)
                .and_then(|i| self.positions.get(i))
            {
                indices.push(p.index);
            }
        }
        if !swiped.is_empty() {
            let swipe = if refresh {
                source.iter().position(|item| item.id == swiped)
            } else {
                self.shown
                    .iter()
                    .position(|item| item.id == swiped)
                    .and_then(|i| self.visible.get(i).copied())
            };
            indices.extend(swipe);
        }
        indices.sort_unstable();
        indices.dedup();
        if !refresh && self.visible == indices {
            return;
        }
        self.visible = indices;
        let mut next = self
            .visible
            .iter()
            .filter_map(|&i| source.row_data(i))
            .collect::<Vec<_>>();

        // A scroll usually removes one row at one edge and creates one at the
        // other. A full reset here would break drags and replay entry animations.
        for i in (0..self.shown.row_count()).rev() {
            let old = self.shown.row_data(i).unwrap();
            if !next.iter().any(|row| row.id == old.id) {
                self.shown.remove(i);
            }
        }
        let mut retained = self.shown.iter();
        let mut old = retained.next();
        for row in &mut next {
            if let Some(same) = old.as_ref().filter(|same| same.id == row.id) {
                row.scrolled_in = same.scrolled_in;
                old = retained.next();
            } else {
                row.scrolled_in = !refresh;
            }
        }
        if old.is_some() {
            // A Ready sort changed the relative order. Avoid reusing a
            // delegate (and its gesture state) for a different file.
            self.shown.set_vec(next);
            return;
        }
        for (i, row) in next.into_iter().enumerate() {
            match self.shown.row_data(i) {
                Some(old) if row.id == old.id => {
                    if row != old {
                        self.shown.set_row_data(i, row);
                    }
                }
                _ => self.shown.insert(i, row),
            }
        }
    }
}

// Each bar needs at least 1 logical pixel and a 2-pixel gap. Combine
// neighboring bars only when those gaps would crowd out the progress itself.
// Keep Session.bars intact so counts and the rest of the app stay exact.
fn meter(
    source: impl Iterator<Item = ProgressSegment>,
    length: usize,
    limit: usize,
) -> Vec<ProgressSegment> {
    let limit = limit.min(length);
    let mut result = Vec::with_capacity(limit);
    let mut source = source;
    for index in 0..limit {
        let start = index * length / limit;
        let end = (index + 1) * length / limit;
        let Some(mut bar) = source.next() else { break };
        let mut completed = bar.weight * bar.fraction;
        let mut largest = bar.weight;
        for item in source.by_ref().take((end - start).saturating_sub(1)) {
            completed += item.weight * item.fraction;
            bar.weight += item.weight;
            if item.weight > largest {
                bar.kind = item.kind;
                largest = item.weight;
            }
            if item.status == TransferStatus::Failed
                || (bar.status != TransferStatus::Failed && item.status != TransferStatus::Paused)
            {
                bar.status = item.status;
            }
        }
        bar.fraction = completed / bar.weight.max(f32::EPSILON);
        result.push(bar);
    }
    result
}

pub fn window(app: &App, rows: Rc<VecModel<Transfer>>) {
    let viewport = RefCell::new(Window::default());
    app.set_viewport_rows(viewport.borrow().shown.clone().into());
    let weak = app.as_weak();
    app.on_reindex_rows(move |refresh| {
        let Some(app) = weak.upgrade() else { return };
        let session = app.global::<Session>();
        let mut viewport = viewport.borrow_mut();
        let phone = app.global::<Flow>().get_phone();
        let limit = ((session.get_row_right() - session.get_row_left()).max(3.) / 3.) as usize;
        if refresh || viewport.meter_limit != limit {
            viewport.meter_limit = limit;
            let bars = session.get_bars();
            if bars.row_count() <= limit {
                session.set_meter_bars(bars);
                if viewport.meter.row_count() > 0 {
                    viewport.meter.clear();
                }
            } else {
                let grouped = meter(bars.iter(), bars.row_count(), limit);
                super::reconcile(&viewport.meter, grouped, |a, b| a.id == b.id);
                session.set_meter_bars(viewport.meter.clone().into());
            }
        }
        let top = app.get_viewport_top();
        viewport.render(
            &rows,
            refresh,
            top..top + app.get_viewport_height().max(0.),
            phone,
            session.get_tracking().then(|| session.get_start_y()),
            session.get_swiped().as_str(),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(size: usize) -> VecModel<Transfer> {
        (0..size)
            .map(|i| Transfer {
                id: format!("item-{i}").into(),
                top: i as f32 * 80.,
                phone_top: i as f32 * 74.,
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn meter_preserves_weighted_progress_and_failed_state() {
        let source = (0..10_000).map(|i| ProgressSegment {
            weight: if i % 2 == 0 { 1. } else { 3. },
            fraction: if i % 2 == 0 { 0. } else { 1. },
            status: if i == 0 {
                TransferStatus::Failed
            } else {
                TransferStatus::Paused
            },
            ..Default::default()
        });
        let bars = meter(source, 10_000, 100);
        assert_eq!(bars.len(), 100);
        assert_eq!(bars[0].status, TransferStatus::Failed);
        assert!(bars.iter().all(|b| b.weight == 200. && b.fraction == 0.75));
    }

    #[test]
    fn ten_thousand_items_keep_only_the_viewport_and_margin_live() {
        let rows = list(10_000);
        let mut window = Window::default();
        window.render(&rows, true, 0.0..800., false, None, "");
        assert_eq!(window.shown.row_count(), 14);
        let mut peak = 0;
        for phone in [false, true] {
            let step = if phone { 74. } else { 80. };
            for index in (0..10_000).step_by(37) {
                let top = index as f32 * step;
                window.render(&rows, false, top..top + 800., phone, None, "");
                peak = peak.max(window.shown.row_count());
                assert!(window
                    .shown
                    .iter()
                    .any(|row| row.id == format!("item-{index}")));
            }
        }
        assert!(peak <= 19, "peak delegate count {peak}");
        assert_eq!(rows.row_count(), 10_000);
    }

    #[test]
    fn scrolling_keeps_drag_and_swipe_targets_without_replaying_entry() {
        let source = list(150);
        let mut window = Window::default();
        window.render(&source, true, 0.0..700., true, None, "");
        window.render(&source, false, 4000.0..4700., true, Some(80.), "item-3");
        assert_eq!(window.shown.row_data(0).unwrap().id, "item-1");
        assert_eq!(window.shown.row_data(1).unwrap().id, "item-3");
        assert!(window.shown.iter().skip(2).all(|r| r.scrolled_in));
        window.render(&source, false, 4000.0..4700., true, None, "");
        assert!(window.shown.iter().all(|r| r.scrolled_in));
        let mut item = source.row_data(0).unwrap();
        item.top = 4000.;
        item.phone_top = 4000.;
        item.selected = true;
        source.set_row_data(0, item);
        window.render(&source, true, 4000.0..4700., true, None, "");
        let first = window.shown.row_data(0).unwrap();
        assert_eq!(first.id, "item-0");
        assert!(first.selected);
        assert!(!first.scrolled_in);
    }
}
