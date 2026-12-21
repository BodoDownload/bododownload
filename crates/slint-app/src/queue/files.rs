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
        s.set_exact_folder(true);
    }
    Ok(())
}
