//! The queue owns the current view, selection and pending undo window.
//! Slint supplies action IDs. Only the dispatcher invokes transfer operations.
pub(crate) mod actions;
mod dispatch;
mod files;
pub mod presentation;
mod removal;
mod selection;
mod sync;

use crate::{
    models, platform, preferences::PreferenceStore, projection::View, ActionId, App, Session,
    Transfer,
};
use bododownload_engine::Engine;
use removal::{Cleanup, Removal, Restart};
use slint::{ComponentHandle, ModelRc, Timer, VecModel};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
struct PauseRequest {
    targets: Vec<String>,
    warned: HashSet<String>,
    bulk: bool,
}

struct Controller {
    engine: Engine,
    view: View,
    rows: Rc<VecModel<Transfer>>,
    history: VecDeque<u64>,
    preferences: PreferenceStore,
    deleting: Vec<String>,
    pausing: PauseRequest,
    anchor: Option<String>,
    drag_base: Option<HashSet<String>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    file_drag: crate::desktop::file_drag::Source,
    pending: Removal,
    cleanup: Cleanup,
    restoring: Vec<Restart>,
    undo: Timer,
    toast: Timer,
    tick: Timer,
    #[cfg(target_os = "android")]
    service: bool,
    #[cfg(target_os = "android")]
    idle_since: Option<std::time::Instant>,
}

fn model<T: 'static + Clone>(values: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(values)).into()
}

pub fn connect(app: &App, engine: Engine, dir: PathBuf, preferences: PreferenceStore) {
    let s = app.global::<Session>();
    let rows = Rc::new(VecModel::default());
    s.set_rows(rows.clone().into());
    models::window(app, rows.clone());
    s.set_default_dir(dir.to_string_lossy().as_ref().into());
    s.set_mobile_storage(platform::MOBILE);
    s.set_ios(cfg!(target_os = "ios"));
    let controller = Rc::new(RefCell::new(Controller {
        engine,
        rows,
        preferences,
        view: View::default(),
        history: VecDeque::new(),
        deleting: Vec::new(),
        pausing: PauseRequest::default(),
        anchor: None,
        drag_base: None,
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        file_drag: crate::desktop::file_drag::Source::new(app),
        restoring: Vec::new(),
        pending: Removal::default(),
        cleanup: Cleanup::default(),
        undo: Timer::default(),
        tick: Timer::default(),
        toast: Timer::default(),
        #[cfg(target_os = "android")]
        service: false,
        #[cfg(target_os = "android")]
        idle_since: None,
    }));
    controller.borrow_mut().sync(app, None);
    let weak = app.as_weak();
    let c = controller.clone();
    s.on_finish_removal(move || {
        let Some(app) = weak.upgrade() else {
            return true;
        };
        let mut ctrl = c.borrow_mut();
        ctrl.commit_removal(&app);
        ctrl.sync(&app, Some(ActionId::Refresh));
        !ctrl.is_cleaning_up()
    });
    selection::connect(app, controller.clone());
    let weak = app.as_weak();
    let c = controller.clone();
    s.on_act(move |action, id| {
        if let Some(app) = weak.upgrade() {
            let mut ctrl = c.borrow_mut();
            if let Err(e) = ctrl.dispatch(&app, action, id.as_str()) {
                ctrl.notify(&app, &e.to_string());
            }
            if action != ActionId::DragFile {
                ctrl.sync(&app, Some(action));
            }
        }
    });
    let weak = app.as_weak();
    s.on_settings_changed(move || {
        if let Some(app) = weak.upgrade() {
            let state = controller.borrow();
            let connections = app.global::<Session>().get_connections() as usize;
            if let Err(e) = state.engine.set_default_connections(connections) {
                state.notify(&app, &e.to_string());
            } else if let Err(e) = state.preferences.save(&app) {
                state.notify(&app, &e.to_string());
            }
        }
    });
}
