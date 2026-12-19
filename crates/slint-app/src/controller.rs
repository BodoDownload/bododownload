use crate::{
    models, platform,
    projection::{self, View},
    App, Flow, Session, Transfer,
};
use bododownload_engine::{
    AddRequest, Download, DownloadState as State, Engine, QueueEdge, QueueMove,
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    fs,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Serialize, Deserialize)]
struct Preferences {
    theme: String,
    appearance: String,
    connections: i32,
    #[serde(default)]
    delete_files: bool,
}

#[derive(Default)]
struct Removal {
    ids: HashSet<String>,
    resume: Vec<String>,
    files: bool,
}

impl Removal {
    fn verb(&self) -> &'static str {
        if self.files {
            "Deleted"
        } else {
            "Removed"
        }
    }
}

struct Controller {
    engine: Engine,
    view: View,
    rows: Rc<VecModel<Transfer>>,
    history: VecDeque<u64>,
    preferences: PathBuf,
    deleting: Vec<String>,
    anchor: Option<String>,
    drag_base: Option<HashSet<String>>,
    pending: Removal,
    restoring: Vec<String>,
    undo: Timer,
    toast: Timer,
    tick: Timer,
}

fn model<T: 'static + Clone>(values: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(values)).into()
}

fn pausable(d: &Download) -> bool {
    matches!(
        d.state,
        State::Preparing | State::Downloading | State::Queued
    )
}

fn resumable(d: &Download) -> bool {
    matches!(d.state, State::Failed | State::Paused)
}

fn apply_selection(set: &mut HashSet<String>, ids: Vec<String>) {
    if ids.iter().all(|id| set.contains(id)) {
        for id in ids {
            set.remove(&id);
        }
    } else {
        set.extend(ids);
    }
}

impl Controller {
    fn notify(&self, app: &App, message: &str) {
        let s = app.global::<Session>();
        if s.get_undo() {
            let action = self.pending.verb();
            s.set_message(format!("{message} · {action} {}", self.pending.ids.len()).into());
            return;
        }
        s.set_message(message.into());
        let weak = app.as_weak();
        self.toast.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(5),
            move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<Session>().set_message("".into());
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
                if row.state == "Completed" && old.state != "Completed" {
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

    fn sync(&mut self, app: &App, action: &str) {
        let s = app.global::<Session>();
        // Undo can run while an active transfer is flushing its checkpoint.
        for id in std::mem::take(&mut self.restoring) {
            if self.pending.ids.contains(&id) {
                continue;
            }
            match self.engine.resume(&id) {
                Err(bododownload_engine::Error::StillStopping) => self.restoring.push(id),
                Err(bododownload_engine::Error::InvalidState(State::Completed)) => (),
                Err(error) => self.notify(app, &error.to_string()),
                Ok(_) => (),
            }
        }
        let mut items = self.engine.list();
        items.retain(|d| !self.pending.ids.contains(&d.id));
        self.view.ready = s.get_ready();
        self.view.query = s.get_query().to_string();
        self.view.sort = s.get_sort().to_string();
        self.view.descending = s.get_descending();
        let settings = self.engine.settings();
        let page = projection::project(&items, settings, &self.view);
        #[cfg(target_os = "android")]
        if (page.active > 0) != (s.get_active() > 0) || action == "init" {
            crate::android::dispatch(
                "active",
                if self.engine.has_running_transfers() {
                    "yes"
                } else {
                    "no"
                },
            );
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
                || !page
                    .rows
                    .iter()
                    .any(|row| row.id == s.get_focused_file() && row.state == "Completed"))
        {
            s.set_focused_file("".into());
        }
        s.set_chosen(self.view.selected.len() as i32);
        s.set_selected_pause(
            items
                .iter()
                .any(|d| self.view.selected.contains(&d.id) && pausable(d)),
        );
        s.set_selected_resume(
            items
                .iter()
                .any(|d| self.view.selected.contains(&d.id) && resumable(d)),
        );
        s.set_pausable(page.can_pause);
        s.set_resumable(page.can_resume);
        s.set_headline(page.headline.into());
        s.set_headline_em(page.em);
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
            |a, b| a.name == b.name,
            |m| s.set_groups(m),
        );
        s.set_filtered(self.view.folder.is_some() || !self.view.kinds.is_empty());
        models::update(
            s.get_filters(),
            page.filters,
            |a, b| a.kind == b.kind,
            |m| s.set_filters(m),
        );
        s.set_list_height(page.height);
        s.set_phone_height(page.phone_height);
        self.update_rows(app, page.rows, matches!(action, "init" | "tab" | "filter"));
        if s.get_opened() && s.get_panel() == "Details" {
            if let Some(d) = items.iter().find(|d| d.id == s.get_detail().id.as_str()) {
                s.set_detail(projection::transfer(d, self.view.selected.contains(&d.id)));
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
        } else if action == "tick" || action == "init" {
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
        if page.active > 0 || self.engine.has_running_transfers() || !self.restoring.is_empty() {
            if !self.tick.running() {
                let weak = app.as_weak();
                self.tick.start(
                    slint::TimerMode::Repeated,
                    Duration::from_secs(1),
                    move || {
                        if let Some(app) = weak.upgrade() {
                            app.global::<Session>().invoke_act("tick".into(), "".into());
                        }
                    },
                );
            }
        } else {
            self.tick.stop();
        }
    }

    fn save(&self, app: &App) -> Result<()> {
        let f = app.global::<Flow>();
        let theme = f
            .get_themes()
            .row_data(f.get_choice() as usize)
            .ok_or("Unknown theme")?;
        let prefs = Preferences {
            theme: theme.key.to_string(),
            appearance: f.get_appearance().to_string(),
            connections: app.global::<Session>().get_connections(),
            delete_files: app.global::<Session>().get_delete_files(),
        };
        let mut file = tempfile::NamedTempFile::new_in(self.preferences.parent().unwrap())?;
        serde_json::to_writer(file.as_file_mut(), &prefs)?;
        file.as_file().sync_all()?;
        file.persist(&self.preferences)?;
        Ok(())
    }

    fn restore(&self, app: &App) {
        let f = app.global::<Flow>();
        f.set_reduced(platform::reduced_motion());
        if let Some(p) = fs::read(&self.preferences)
            .ok()
            .and_then(|data| serde_json::from_slice::<Preferences>(&data).ok())
        {
            let index = f
                .get_themes()
                .iter()
                .position(|t| t.key.as_str() == p.theme)
                .unwrap_or_default();
            f.set_choice(index as i32);
            if matches!(p.appearance.as_str(), "dark" | "light" | "auto") {
                f.set_appearance(p.appearance.into());
            }
            app.global::<Session>()
                .set_delete_files(!platform::MOBILE && p.delete_files);
            app.global::<Session>()
                .set_connections(p.connections.clamp(1, 64));
        }
    }

    fn commit_removal(&mut self, app: &App) -> Result<()> {
        self.undo.stop();
        let s = app.global::<Session>();
        if s.get_undo() {
            s.set_undo(false);
            s.set_message("".into());
        }
        let pending = std::mem::take(&mut self.pending);
        let mut failure = None;
        for id in pending.ids {
            #[cfg(target_os = "android")]
            let result = crate::android::remove(&self.engine, &id, pending.files);
            #[cfg(not(target_os = "android"))]
            let result = if pending.files {
                self.engine.trash(&id, platform::trash)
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

    fn remove_later(&mut self, app: &App) -> Result<()> {
        self.commit_removal(app)?;
        let s = app.global::<Session>();
        let mut pending = Removal {
            files: s.get_delete_files(),
            ..Default::default()
        };
        for id in self.deleting.drain(..) {
            if let Ok(d) = self.engine.download(&id) {
                if pausable(&d) {
                    if self.engine.pause(&id).is_err() {
                        continue;
                    }
                    pending.resume.push(id.clone());
                } else if !resumable(&d) && !matches!(d.state, State::Completed | State::Canceled) {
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
        s.set_message(
            format!(
                "{} {count} download{}",
                pending.verb(),
                if count == 1 { "" } else { "s" }
            )
            .into(),
        );
        s.set_undo(true);
        self.pending = pending;
        let weak = app.as_weak();
        self.undo.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(10),
            move || {
                if let Some(app) = weak.upgrade() {
                    app.global::<Session>()
                        .invoke_act("commit".into(), "".into());
                }
            },
        );
        Ok(())
    }

    fn action(&mut self, app: &App, cmd: &str, id: &str) -> Result<()> {
        let s = app.global::<Session>();
        if matches!(cmd, "tab" | "clear-filter" | "kind" | "all-kinds") {
            self.view.folder = None;
            s.set_folder_view("".into());
        }
        match cmd {
            "focus-file" => {
                self.anchor = Some(id.to_owned());
                s.set_focused_file(id.into());
                app.invoke_focus_queue();
            }
            "tick" | "refresh" | "filter" => (),
            "tab" | "clear" => {
                s.set_focused_file("".into());
                self.anchor = None;
                self.view.selected.clear();
            }
            "all-kinds" => self.view.kinds.clear(),
            "kind" => apply_selection(&mut self.view.kinds, vec![id.to_string()]),
            "clear-filter" => {
                self.view.kinds.clear();
                s.set_query("".into());
            }
            "toggle" => {
                self.anchor = Some(id.to_owned());
                apply_selection(&mut self.view.selected, vec![id.to_string()]);
            }
            "range" => {
                let mut rows: Vec<_> = self.rows.iter().collect();
                if !s.get_ready() {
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
            }
            "select-all" | "group" => {
                let ids = self
                    .rows
                    .iter()
                    .filter(|d| cmd == "select-all" || d.group == id)
                    .map(|d| d.id.to_string())
                    .collect();
                apply_selection(&mut self.view.selected, ids);
            }
            "menu" => {
                let rows: Vec<_> = self.rows.iter().collect();
                let item = rows
                    .iter()
                    .find(|row| row.id == id)
                    .ok_or("Download unavailable")?;
                s.set_commands(model(crate::commands::actions(
                    item,
                    &rows,
                    app.global::<Flow>().get_phone(),
                    platform::MOBILE,
                )));
                s.set_detail(item.clone());
                s.invoke_show("Actions".into());
            }
            "details" | "fresh" => {
                let d = self.engine.download(id)?;
                s.set_detail(projection::transfer(&d, self.view.selected.contains(id)));
                if cmd == "fresh" {
                    s.set_link("".into());
                    s.invoke_show("Use a fresh link".into());
                } else {
                    s.invoke_show("Details".into());
                }
            }
            "copy" => {
                app.invoke_copy_link(self.engine.download(id)?.url.into());
                self.notify(app, "Link copied");
            }
            "limit" => {
                self.engine.set_max_active(id.parse()?)?;
            }
            "speed" => {
                let n: f64 = id.trim().replace(',', ".").parse()?;
                if !n.is_finite() || n < 0. {
                    return Err("Enter a speed limit in MB/s.".into());
                }
                let tenths = (n.min(100_000.) * 10.).round() as u64;
                self.engine
                    .set_speed_limit((tenths > 0).then_some(tenths * 100_000))?;
            }
            "hold" => {
                self.engine
                    .set_queue_held(!self.engine.settings().queue_held)?;
            }
            "front" | "back" => {
                self.engine.move_download(
                    id,
                    QueueMove::Edge(if cmd == "front" {
                        QueueEdge::Front
                    } else {
                        QueueEdge::Back
                    }),
                )?;
            }
            "pause" => {
                self.engine.pause(id)?;
            }
            "resume" => {
                self.engine.resume(id)?;
            }
            "resume-paused" => {
                // The desktop toolbar resumes paused transfers without retrying failures.
                for d in self.engine.list() {
                    if d.state == State::Paused && !self.pending.ids.contains(&d.id) {
                        self.engine.resume(&d.id)?;
                    }
                }
                self.view.selected.clear();
            }
            "pause-all" | "resume-all" | "pause-selected" | "resume-selected" | "toggle-bulk" => {
                let targets: Vec<_> = self
                    .engine
                    .list()
                    .into_iter()
                    .filter(|d| {
                        !self.pending.ids.contains(&d.id)
                            && (cmd.ends_with("-all") || self.view.selected.contains(&d.id))
                    })
                    .collect();
                let pause = cmd.starts_with("pause")
                    || cmd == "toggle-bulk" && targets.iter().any(pausable);
                for d in targets {
                    if pause && pausable(&d) {
                        self.engine.pause(&d.id)?;
                    }
                    if !pause && resumable(&d) {
                        self.engine.resume(&d.id)?;
                    }
                }
                self.view.selected.clear();
            }
            "delete" => {
                self.deleting = if id.is_empty() {
                    self.view.selected.iter().cloned().collect()
                } else {
                    vec![id.to_string()]
                };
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
                s.invoke_show("Delete downloads?".into());
            }
            "confirm" => {
                self.save(app)?;
                self.remove_later(app)?;
            }
            "commit" => self.commit_removal(app)?,
            "undo" => {
                self.undo.stop();
                s.set_message("".into());
                s.set_undo(false);
                let pending = std::mem::take(&mut self.pending);
                self.restoring.extend(pending.resume);
            }
            "open" | "reveal" => {
                let download = self.engine.download(id)?;
                if download.state != State::Completed {
                    return Err("Wait for the download to finish first.".into());
                }
                if cmd == "reveal" && platform::MOBILE {
                    let row = projection::transfer(&download, false);
                    s.invoke_dismiss();
                    self.view.kinds.clear();
                    self.view.selected.clear();
                    self.view.folder = Some(download.directory);
                    s.set_folder_view(row.category);
                    s.set_query("".into());
                    s.set_ready(true);
                    s.set_focused_file(id.into());
                } else {
                    #[cfg(target_os = "android")]
                    crate::android::open_file(&self.engine, &download)?;
                    #[cfg(not(target_os = "android"))]
                    {
                        let path = self
                            .engine
                            .completed_file(id)
                            .map_err(|_| "The file was moved, changed or deleted.")?;
                        #[cfg(target_os = "ios")]
                        platform::open_file(&path)?;
                        #[cfg(not(any(target_os = "ios", target_os = "android")))]
                        {
                            let weak = app.as_weak();
                            let open = cmd == "open";
                            tokio::task::spawn_blocking(move || {
                                let result = if open {
                                    platform::open_file(&path)
                                } else {
                                    platform::reveal(&path)
                                };
                                if let Err(e) = result {
                                    let _ = weak.upgrade_in_event_loop(move |app| {
                                        app.global::<Session>()
                                            .invoke_act("error".into(), e.to_string().into())
                                    });
                                }
                            });
                        }
                    }
                }
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            "browse" => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_directory(s.get_destination().as_str())
                    .pick_folder()
                {
                    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
                    crate::FOLDERS.with(|slot| {
                        slot.get()
                            .ok_or("Folder access unavailable.")?
                            .remember(dir.to_string_lossy().as_ref())
                    })?;
                    s.set_destination(dir.to_string_lossy().as_ref().into());
                }
            }
            _ => return Err(format!("Unknown command {cmd}").into()),
        }
        Ok(())
    }
}

fn submit(app: &App, engine: Engine) {
    let s = app.global::<Session>();
    if s.get_busy() {
        return;
    }
    // On Android, focus-out commits the composing span into the text binding.
    // Read both the URL and the optional file name after that event.
    if platform::MOBILE {
        app.invoke_focus_queue();
    }
    if s.get_link().trim().is_empty() {
        s.invoke_act("error".into(), "Paste an HTTP or HTTPS link.".into());
        return;
    }
    let replacing = s.get_opened() && s.get_panel() == "Use a fresh link";
    let id = s.get_detail().id.to_string();
    let filename = if s.get_filename().trim().is_empty()
        && s.get_probed_link().as_str() == s.get_link().trim()
    {
        s.get_preview_name()
    } else {
        s.get_filename()
    };
    let mut req = AddRequest {
        url: s.get_link().trim().to_string(),
        directory: if platform::MOBILE {
            s.get_default_dir()
        } else {
            s.get_destination()
        }
        .to_string(),
        file_name: (!filename.trim().is_empty()).then(|| filename.trim().to_string()),
        connections: Some(s.get_streams().clamp(1, 64) as usize),
    };
    let link = s.get_link().to_string();
    let panel = s.get_panel().to_string();
    let dialog = s.get_opened();
    if !url::Url::parse(&req.url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    }) {
        s.invoke_act("error".into(), "Paste an HTTP or HTTPS link.".into());
        return;
    }
    if dialog && !replacing && !s.get_target().is_empty() {
        s.invoke_network("send".into(), s.get_target());
        return;
    }
    s.set_busy(true);
    let weak = app.as_weak();
    tokio::spawn(async move {
        let result = if replacing {
            engine.replace_link(&id, &req.url).await
        } else {
            if req.file_name.is_none() {
                req.file_name = engine.probe_link(&req.url).await.ok().map(|p| p.file_name);
            }
            engine.add(req).await
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            s.set_busy(false);
            match result {
                Ok(_) => {
                    if s.get_link().as_str() == link {
                        s.set_link("".into());
                    }
                    if dialog && s.get_panel().as_str() == panel {
                        s.invoke_dismiss();
                    }
                    s.invoke_tab(false);
                }
                Err(e) => s.invoke_act("error".into(), e.to_string().into()),
            }
        });
    });
}

pub fn connect(app: &App, engine: Engine, dir: PathBuf, preferences: PathBuf) {
    let s = app.global::<Session>();
    let rows = Rc::new(VecModel::default());
    s.set_rows(rows.clone().into());
    s.set_default_dir(dir.to_string_lossy().as_ref().into());
    s.set_mobile_storage(platform::MOBILE);
    s.set_ios(cfg!(target_os = "ios"));
    let controller = Rc::new(RefCell::new(Controller {
        engine: engine.clone(),
        rows,
        preferences,
        view: View::default(),
        history: VecDeque::new(),
        deleting: Vec::new(),
        anchor: None,
        drag_base: None,
        restoring: Vec::new(),
        pending: Removal::default(),
        undo: Timer::default(),
        tick: Timer::default(),
        toast: Timer::default(),
    }));
    controller.borrow().restore(app);
    controller.borrow_mut().sync(app, "init");
    let weak = app.as_weak();
    let c = controller.clone();
    s.on_select_box(move |event, from, to, additive, id| {
        let Some(app) = weak.upgrade() else { return };
        let mut ctrl = c.borrow_mut();
        let before = match event.as_str() {
            "begin" => {
                ctrl.drag_base = Some(ctrl.view.selected.clone());
                return;
            }
            "cancel" => ctrl.drag_base.take().unwrap_or_default(),
            "move" => {
                let Some(base) = &ctrl.drag_base else { return };
                let mut set = if additive {
                    base.clone()
                } else {
                    HashSet::new()
                };
                let remove = !id.is_empty() && base.contains(id.as_str());
                let phone = app.global::<Flow>().get_phone();
                let height = if ctrl.view.ready {
                    64.
                } else if phone {
                    66.
                } else {
                    72.
                };
                for (i, row) in ctrl.rows.iter().enumerate() {
                    let top = if ctrl.view.ready {
                        64. * i as f32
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
            _ => {
                ctrl.drag_base = None;
                return;
            }
        };
        if before != ctrl.view.selected {
            ctrl.view.selected = before;
            ctrl.sync(&app, "selection");
        }
    });
    let weak = app.as_weak();
    let c = controller.clone();
    s.on_act(move |action: SharedString, id: SharedString| {
        if let Some(app) = weak.upgrade() {
            let mut ctrl = c.borrow_mut();
            if action == "error" {
                ctrl.notify(&app, id.as_str());
            } else if let Err(e) = ctrl.action(&app, action.as_str(), id.as_str()) {
                ctrl.notify(&app, &e.to_string());
            }
            ctrl.sync(&app, action.as_str());
        }
    });
    let weak = app.as_weak();
    s.on_settings_changed(move || {
        if let Some(app) = weak.upgrade() {
            let state = controller.borrow();
            if let Err(e) = state.save(&app) {
                state.notify(&app, &e.to_string());
            }
        }
    });
    let weak = app.as_weak();
    s.on_submit(move || {
        if let Some(app) = weak.upgrade() {
            submit(&app, engine.clone());
        }
    });
}
