//! Desktop file operations use the native host. Mobile reveal navigates to
//! the containing folder without exporting private files.
use super::{actions, Controller, Result};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::PanelId;
use crate::{platform, projection, ActionId, App, Session};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use bododownload_engine::Engine;
use slint::ComponentHandle;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::path::PathBuf;

impl Controller {
    pub(super) fn open_file(&mut self, app: &App, cmd: ActionId, id: &str) -> Result<()> {
        let s = app.global::<Session>();
        let download = self.engine.download(id)?;
        if !actions::accepts(cmd, actions::primary(&download)) {
            return Err("Wait for the download to finish first.".into());
        }
        if cmd == ActionId::Reveal && platform::MOBILE {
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
                    let open = cmd == ActionId::Open;
                    tokio::task::spawn_blocking(move || {
                        let result = if open {
                            platform::open_file(&path)
                        } else {
                            platform::reveal(&path)
                        };
                        if let Err(e) = result {
                            let _ = weak.upgrade_in_event_loop(move |app| {
                                app.global::<Session>()
                                    .invoke_act(crate::ActionId::Notify, e.to_string().into())
                            });
                        }
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn browse(app: &App) -> Result<()> {
    let s = app.global::<Session>();
    let request = s.get_request_id();
    platform::pick_folder(app, &s.get_destination(), move |app, dir| {
        let s = app.global::<Session>();
        // Another form may be open by now.
        if s.get_opened() && s.get_panel() == PanelId::NewDownload && s.get_request_id() == request
        {
            if let Some(dir) = chosen(app, dir) {
                s.set_destination(dir.to_string_lossy().as_ref().into());
                s.set_exact_folder(true);
            }
        }
    });
    Ok(())
}

/// The queue view is borrowed while the macOS and Windows dialogs run, so report an error later.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn chosen(app: &App, dir: std::result::Result<Option<PathBuf>, String>) -> Option<PathBuf> {
    dir.unwrap_or_else(|error| {
        let _ = app.as_weak().upgrade_in_event_loop(move |app| {
            app.global::<Session>()
                .invoke_act(ActionId::Notify, error.into());
        });
        None
    })
}

/// Details must still show this download when the folder dialog closes.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn can_relocate(s: &Session, engine: &Engine, id: &str) -> bool {
    s.get_opened()
        && s.get_panel() == PanelId::Details
        && s.get_detail().id == id
        && s.get_moving().is_empty()
        && engine
            .transfer_activity(id)
            .is_ok_and(actions::can_relocate)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Controller {
    pub(super) fn relocate(&self, app: &App, id: &str) -> Result<()> {
        let engine = self.engine.clone();
        let current = engine.download(id)?.directory;
        let id = id.to_owned();
        platform::pick_folder(app, &current, move |app, dir| {
            let s = app.global::<Session>();
            let Some(dir) = chosen(app, dir).filter(|_| can_relocate(&s, &engine, &id)) else {
                return;
            };
            // The engine reserves this download. Everything else stays usable.
            s.set_moving(id.as_str().into());
            let weak = app.as_weak();
            // The Linux dialog answers after the action that opened it has updated the list.
            let _ = weak.upgrade_in_event_loop(|app| {
                app.global::<Session>()
                    .invoke_act(ActionId::Refresh, "".into());
            });
            tokio::spawn(async move {
                let result = engine.relocate(&id, dir).await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    s.set_moving("".into());
                    let message = match result {
                        Ok(()) => "Download folder changed".to_string(),
                        Err(error) => error.to_string(),
                    };
                    s.invoke_act(ActionId::Notify, message.into());
                });
            });
        });
        Ok(())
    }
}
