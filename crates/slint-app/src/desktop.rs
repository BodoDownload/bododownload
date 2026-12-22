use crate::{incoming::desktop::Inbox, offer, App, Session};
use bododownload_engine::{DownloadErrorCode, DownloadState, Engine};
use notify::Watcher;
use slint::ComponentHandle;
use std::{
    cell::OnceCell,
    fs,
    io::{self, Write},
    path::Path,
    sync::Arc,
};

mod browsers;
mod extension;
pub(crate) mod file_drag;
mod notification_batch;

// A second native messaging process forwards only the manifest path. The owner
// checks the path, originating browser and live lock again in Inbox::receive.
pub fn acquire(state: &Path) -> io::Result<Option<fs::File>> {
    let dir = state.join("launch");
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("instance.lock"))?;
    let owner = match lock.try_lock() {
        Ok(()) => true,
        Err(fs::TryLockError::WouldBlock) => false,
        Err(fs::TryLockError::Error(e)) => return Err(e),
    };
    let args = std::env::args_os()
        .filter_map(|v| v.into_string().ok())
        .collect::<Vec<_>>();
    let path = args
        .windows(2)
        .find(|pair| pair[0] == "--browser-offer")
        .map(|pair| &pair[1]);
    if !owner || path.is_some() {
        let mut request = tempfile::NamedTempFile::new_in(&dir)?;
        if let Some(path) = path {
            request.write_all(path.as_bytes())?;
        }
        request.persist_noclobber(dir.join(format!("{}.launch", uuid::Uuid::new_v4())))?;
    }
    Ok(owner.then_some(lock))
}

fn drain(dir: &Path, inbox: &Inbox, app: Option<&App>) {
    let Ok(files) = dir.read_dir() else { return };
    for entry in files.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|x| x == "launch")
            || !path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_file() && m.len() < 8192)
        {
            continue;
        }
        let Ok(value) = fs::read_to_string(&path) else {
            continue;
        };
        if fs::remove_file(&path).is_err() {
            continue;
        }
        if !value.is_empty() {
            inbox.receive(&["--browser-offer".into(), value]);
            continue;
        }
        if let Some(app) = app {
            crate::lifecycle::show(app);
        }
    }
}

fn boxed(watcher: impl Watcher + 'static) -> Box<dyn Watcher> {
    Box::new(watcher)
}

/// Tell the handler about launches from other processes. Linux can run out of file watches.
/// The queue must still open then, so look at the folder every second instead.
fn watch<H: notify::EventHandler + Clone>(
    dir: &Path,
    handler: H,
    native: impl FnOnce(H) -> notify::Result<Box<dyn Watcher>>,
) -> Option<Box<dyn Watcher>> {
    let start = |watcher: notify::Result<Box<dyn Watcher>>| -> notify::Result<Box<dyn Watcher>> {
        let mut watcher = watcher?;
        watcher.watch(dir, notify::RecursiveMode::NonRecursive)?;
        Ok(watcher)
    };
    let error = match start(native(handler.clone())) {
        Ok(watcher) => return Some(watcher),
        Err(error) => error,
    };
    eprintln!("Could not watch for browser downloads, checking every second: {error}");
    let every = notify::Config::default().with_poll_interval(std::time::Duration::from_secs(1));
    start(notify::PollWatcher::new(handler, every).map(boxed))
        .inspect_err(|error| eprintln!("Could not check for browser downloads: {error}"))
        .ok()
}

fn offers_done(app: &App, engine: &Engine, inbox: &Inbox) {
    if app.window().is_visible() {
        return;
    }
    if engine.has_transfer_work()
        || engine.has_running_transfers()
        || (engine.settings().queue_held
            && engine
                .list()
                .iter()
                .any(|d| d.state == DownloadState::Queued))
    {
        let _ = app.show();
        app.window().set_minimized(true);
    } else if !cfg!(any(target_os = "macos", windows)) && inbox.idle(true) {
        let _ = slint::quit_event_loop();
    }
}

#[cfg(target_os = "macos")]
use crate::macos::notify as send_notification;

#[cfg(not(target_os = "macos"))]
fn send_notification(title: &str, body: &str) {
    let mut notice = notify_rust::Notification::new();
    notice.appname("BodoDownload").summary(title).body(body);
    // The installer puts this ID on the Start menu shortcut. Without it, Windows shows the
    // notice as one from PowerShell. A development build has no shortcut.
    #[cfg(all(windows, feature = "production"))]
    notice.app_id(env!("BODO_APP_ID"));
    let _ = notice.show();
}

fn notifications(engine: Engine, inbox: Arc<Inbox>, app: &App) {
    let mut events = engine.transfer_events();
    let weak = app.as_weak();
    let task = tokio::spawn(async move {
        let mut batch = notification_batch::TransferBatch::default();
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    batch.interrupt();
                    continue;
                }
                Err(_) => break,
            };
            let all = batch.finished(&event);
            let title = match event.state {
                DownloadState::Failed => {
                    let Some(failed) = inbox.reportable_failure(&engine, &event.id).await else {
                        continue;
                    };
                    if failed.error_code == Some(DownloadErrorCode::LinkRefreshRequired) {
                        "Download needs a fresh link"
                    } else {
                        "Download failed"
                    }
                }
                DownloadState::Completed => "Download finished",
                _ => continue,
            };
            if weak
                .upgrade_in_event_loop(|app| {
                    app.global::<Session>()
                        .invoke_act(crate::ActionId::Refresh, "".into())
                })
                .is_err()
            {
                break;
            }
            tokio::task::spawn_blocking(move || {
                send_notification(title, &event.file_name);
                if all {
                    send_notification("All downloads finished", "");
                }
            });
        }
    });
    // End the listener with the UI even if the engine is still in a checkpoint.
    app.global::<Session>()
        .on_stop_notifications(move || task.abort());
}

pub fn connect(app: &App, state: &Path, engine: Engine) -> Result<(), Box<dyn std::error::Error>> {
    let dir = state.join("launch");
    let session = app.global::<Session>();
    session.set_browser_enabled(!cfg!(feature = "mac-app-store"));
    if cfg!(all(
        feature = "production",
        not(feature = "mac-app-store"),
        not(debug_assertions)
    )) && !crate::platform::tester_build()
    {
        session.set_auto_register(true);
        extension::refresh(app, false);
    }
    let inbox = Arc::new(Inbox::default());
    let weak = app.as_weak();
    let launched = move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| {
            matches!(
                e.kind,
                notify::EventKind::Create(_) | notify::EventKind::Modify(_)
            )
        }) {
            let _ = weak.upgrade_in_event_loop(|app| {
                app.global::<Session>()
                    .invoke_browser(crate::BrowserAction::Drain)
            });
        }
    };
    let watcher = watch(&dir, launched, |handler| {
        notify::recommended_watcher(handler).map(boxed)
    });
    notifications(engine.clone(), inbox.clone(), app);
    let s = app.global::<Session>();
    let weak = app.as_weak();
    let card = OnceCell::new();
    s.on_browser(move |cmd| {
        let _keep = &watcher;
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        match cmd {
            crate::BrowserAction::Register => extension::refresh(&app, true),
            crate::BrowserAction::Extension | crate::BrowserAction::ExtensionFolder => {
                if let Err(e) = extension::open(cmd == crate::BrowserAction::ExtensionFolder) {
                    s.invoke_act(crate::ActionId::Notify, e.to_string().into());
                }
            }
            crate::BrowserAction::Drain | crate::BrowserAction::Poll => {
                if cmd == crate::BrowserAction::Drain {
                    drain(&dir, &inbox, Some(&app));
                }
                if !inbox.idle(false) && card.get().is_none() {
                    match offer::create(&app, engine.clone(), inbox.clone()) {
                        Ok(window) => {
                            let _ = card.set(window);
                        }
                        Err(e) => {
                            inbox.decline_all(false);
                            s.invoke_act(crate::ActionId::Notify, e.to_string().into());
                        }
                    }
                }
                if let Some(window) = card.get() {
                    offer::present(&app, window, &inbox);
                }
                if !s.get_browser_pending() && (cmd == crate::BrowserAction::Poll || offer_only()) {
                    offers_done(&app, &engine, &inbox);
                }
            }
            crate::BrowserAction::Quit => {
                inbox.decline_all(true);
                // Answer launches that arrived after the last look at the folder.
                drain(&dir, &inbox, None);
                s.invoke_stop_notifications();
            }
            _ => (),
        }
    });
    let weak = app.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(app) = weak.upgrade() {
            app.global::<Session>()
                .invoke_browser(crate::BrowserAction::Drain);
        }
    });
    Ok(())
}

pub fn offer_only() -> bool {
    std::env::args_os().any(|s| s == "--browser-offer")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn a_launch_still_arrives_when_the_system_cannot_watch_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (sender, events) = mpsc::channel();
        let watcher = watch(
            dir.path(),
            move |event: notify::Result<notify::Event>| {
                let _ = sender.send(event);
            },
            |_| Err(notify::Error::generic("No file watches are left")),
        );
        assert!(watcher.is_some());
        let launch = dir.path().join("second.launch");
        fs::write(&launch, "offer.json").unwrap();
        events
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        drain(dir.path(), &Inbox::default(), None);
        assert!(!launch.exists());
    }
}
