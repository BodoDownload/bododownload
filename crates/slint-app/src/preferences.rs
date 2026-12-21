//! Save ordered snapshots away from the UI thread. A filesystem sync on a
//! button callback can otherwise block the first frames of a dismissal.
use crate::{platform, App, Flow, Session};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

#[derive(Serialize, Deserialize)]
struct Preferences {
    theme: String,
    appearance: String,
    connections: i32,
    #[serde(default)]
    delete_files: bool,
}

impl Preferences {
    fn write(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing preferences directory")?)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

pub struct PreferenceStore {
    sender: Option<mpsc::Sender<Preferences>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl PreferenceStore {
    pub fn open(app: &App, path: PathBuf) -> Self {
        Self::restore(app, &path);
        let weak = app.as_weak();
        let (sender, updates) = mpsc::channel::<Preferences>();
        let worker = thread::spawn(move || {
            for snapshot in updates {
                if let Err(error) = snapshot.write(&path) {
                    let message = error.to_string();
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        app.global::<Session>()
                            .invoke_act(crate::ActionId::Notify, message.into());
                    });
                }
            }
        });
        Self {
            sender: Some(sender),
            worker: Some(worker),
        }
    }

    pub fn save(&self, app: &App) -> Result<(), Box<dyn std::error::Error>> {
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
        self.sender
            .as_ref()
            .ok_or("Preferences are closed")?
            .send(prefs)?;
        Ok(())
    }

    fn restore(app: &App, path: &Path) {
        let f = app.global::<Flow>();
        f.set_reduced(platform::reduced_motion());
        if let Some(p) = fs::read(path)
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
}

impl Drop for PreferenceStore {
    fn drop(&mut self) {
        // Closing the channel drains all queued saves before shutdown.
        drop(self.sender.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
