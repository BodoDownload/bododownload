//! Desktop file operations use the native host. Mobile reveal navigates to
//! the containing folder without exporting private files.
use super::{actions, Controller, Result};
use crate::{platform, projection, ActionId, App, Session};
use slint::ComponentHandle;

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
pub(super) fn browse(s: &Session) -> Result<()> {
    if let Some(dir) = pick_folder(&s.get_destination())? {
        s.set_destination(dir.to_string_lossy().as_ref().into());
        s.set_exact_folder(true);
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn pick_folder(current: &str) -> Result<Option<std::path::PathBuf>> {
    if let Some(dir) = rfd::FileDialog::new().set_directory(current).pick_folder() {
        #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
        crate::FOLDERS.with(|slot| {
            slot.get()
                .ok_or("Folder access unavailable.")?
                .remember(dir.to_string_lossy().as_ref())
        })?;
        return Ok(Some(dir));
    }
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Controller {
    pub(super) fn relocate(&self, app: &App, id: &str) -> Result<()> {
        let Some(dir) = pick_folder(&self.engine.download(id)?.directory)? else {
            return Ok(());
        };
        let engine = self.engine.clone();
        let weak = app.as_weak();
        let id = id.to_owned();
        let s = app.global::<Session>();
        s.set_moving(true);
        s.set_busy(true);
        tokio::spawn(async move {
            let result = engine.relocate(&id, dir).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                s.set_moving(false);
                s.set_busy(false);
                let message = match result {
                    Ok(()) => "Download folder changed".to_string(),
                    Err(error) => error.to_string(),
                };
                s.invoke_act(ActionId::Notify, message.into());
            });
        });
        Ok(())
    }
}
