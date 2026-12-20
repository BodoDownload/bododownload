//! Dev is an opt-in, build-numbered channel independent of every store.
//! Discover updates automatically, but wait for consent before moving bytes
//! or handing the app to an OS installer.
use super::{dev_feed, App, Session};
use bododownload_engine::Engine;
use slint::ComponentHandle;
use std::{path::PathBuf, time::Duration};

#[cfg(any(windows, target_os = "macos"))]
thread_local! {
    static INSTALL: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn finish() -> std::io::Result<()> {
    if let Some(path) = INSTALL.take() {
        if let Err(error) = super::desktop_dev::install(&path) {
            eprintln!("Cannot start the Dev installer: {error}");
            // The old bundle is still installed. Reopen it and let the user retry.
            std::process::Command::new(std::env::current_exe()?)
                .env("BODO_DEV_INSTALL_FAILED", "1")
                .spawn()?;
        }
    }
    Ok(())
}

pub(super) fn connect(app: &App, engine: Engine, state: PathBuf) {
    let Some(package) = dev_feed::target(std::env::consts::OS, std::env::consts::ARCH) else {
        return;
    };
    let Some(current) = option_env!("BODO_DEV_BUILD").and_then(|s| s.parse::<u64>().ok()) else {
        return;
    };
    let weak = app.as_weak();
    tokio::spawn(async move {
        #[cfg(not(target_os = "ios"))]
        super::dev_package::clean(&state);
        let mut offered = current;
        loop {
            let interval = match dev_feed::check(offered, package).await {
                Ok(Some(update)) => {
                    offered = update.build;
                    let engine = engine.clone();
                    let state = state.clone();
                    if weak
                        .upgrade_in_event_loop(move |app| show(&app, engine, state, update))
                        .is_err()
                    {
                        break;
                    }
                    30
                }
                Ok(None) => 30,
                Err(_) => {
                    eprintln!("Dev update check unavailable");
                    10
                }
            };
            tokio::time::sleep(Duration::from_secs(interval * 60)).await;
        }
    });
}

fn show(app: &App, engine: Engine, state: PathBuf, update: dev_feed::Update) {
    let s = app.global::<Session>();
    let weak = app.as_weak();
    let version = format!("Dev build {}", update.build);
    let failed = std::env::var_os("BODO_DEV_INSTALL_FAILED").is_some();
    if s.get_release_busy() {
        s.invoke_cancel_update();
    }
    s.set_release_dev(true);
    s.set_release_required(false);
    s.set_release_busy(false);
    s.set_release_error(if failed {
        "Couldn’t start the installer. Please try again.".into()
    } else {
        "".into()
    });
    s.set_release_action(
        if cfg!(target_os = "ios") {
            "View build"
        } else {
            "Update now"
        }
        .into(),
    );
    s.set_release_note(
        if cfg!(target_os = "ios") {
            "Use the Mac helper to update this simulator."
        } else if cfg!(any(target_os = "linux", target_os = "android")) {
            "Confirm the installation on your device."
        } else {
            "The app will close to install the update."
        }
        .into(),
    );
    s.set_release_version(version.clone().into());
    s.on_accept_release(move || {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if s.get_release_busy() || s.get_release_version() != version.as_str() {
            return;
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (&state, &engine);
            let url = format!(
                "https://github.com/BodoDownload/bododownload/actions/runs/{}",
                update.run
            );
            if super::open(&url).is_ok() {
                s.set_release_version("".into());
            } else {
                s.set_release_error("Couldn’t open the download.".into());
            }
        }
        #[cfg(not(target_os = "ios"))]
        {
            if blocked(&s, &engine) {
                return;
            }
            s.set_release_busy(true);
            s.set_release_error("".into());
            let weak = app.as_weak();
            let update = update.clone();
            let state = state.clone();
            let version = version.clone();
            let engine = engine.clone();
            let task = tokio::spawn(async move {
                let run = update.run;
                let result = super::dev_package::download(update, state).await;
                if result.is_err() {
                    eprintln!("Could not obtain a verified Dev package for run {run}");
                }
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    // Dismissal or a newer offer invalidates this consent.
                    if s.get_release_version() != version.as_str() {
                        return;
                    }
                    s.set_release_busy(false);
                    match result {
                        Ok(path) if !blocked(&s, &engine) => install(&app, &engine, path),
                        Ok(_) => s.set_release_error("Finish downloads and try again.".into()),
                        Err(_) => s.set_release_error(
                            "Couldn’t download or verify the update. Try again.".into(),
                        ),
                    }
                });
            });
            s.on_cancel_update(move || task.abort());
        }
    });
}

#[cfg(not(target_os = "ios"))]
fn blocked(s: &Session<'_>, engine: &Engine) -> bool {
    s.get_busy() || s.get_accepting() || s.get_active() > 0 || engine.has_running_transfers()
}

#[cfg(not(target_os = "ios"))]
fn install(app: &App, _engine: &Engine, path: PathBuf) {
    let s = app.global::<Session>();
    #[cfg(any(windows, target_os = "macos"))]
    {
        if s.get_undo() && !s.invoke_finish_removal() {
            s.set_release_error("Couldn’t save the queue. Try again.".into());
            return;
        }
        _engine.suspend_dispatch();
        if blocked(&s, _engine) {
            _engine.resume_dispatch();
            s.set_release_error("Finish downloads and try again.".into());
            return;
        }
        INSTALL.set(Some(path));
        s.invoke_request_quit();
    }
    #[cfg(target_os = "android")]
    if crate::android::install_dev_update(&path) {
        s.set_release_version("".into());
    } else {
        s.set_release_error("Couldn’t open the installer. Check permissions and try again.".into());
    }
    #[cfg(target_os = "linux")]
    {
        let weak = app.as_weak();
        let version = s.get_release_version().to_string();
        s.set_release_busy(true);
        tokio::task::spawn_blocking(move || {
            let opened = super::desktop_dev::install(&path).is_ok();
            let _ = weak.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                if s.get_release_version() != version.as_str() {
                    return;
                }
                s.set_release_busy(false);
                if opened {
                    s.set_release_version("".into());
                } else {
                    s.set_release_error("Couldn’t open the package installer.".into());
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_keeps_dev_separate_and_dismissal_revokes_installation() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let app = App::new().unwrap();
        let s = app.global::<Session>();
        if !crate::platform::tester_build() {
            // A stable binary has no Dev build ID, and no pending Dev install.
            connect(&app, engine.clone(), dir.path().to_owned());
            assert!(!s.get_release_modal());
            #[cfg(any(windows, target_os = "macos"))]
            finish().unwrap();
        }
        let item = dev_feed::Update {
            build: 123,
            id: 900,
            run: 34,
            package: dev_feed::target("windows", "x86_64").unwrap(),
            bytes: 1,
            digest: "0".repeat(64),
        };
        show(&app, engine, dir.path().to_owned(), item);
        assert!(s.get_release_modal() && s.get_release_dev());
        assert!(!s.get_release_required());
        assert_eq!(s.get_release_version(), "Dev build 123");
        assert_eq!(s.get_release_action(), "Update now");
        s.set_accepting(true);
        s.invoke_accept_release();
        assert!(!s.get_release_busy());
        s.set_accepting(false);
        let cancelled = std::rc::Rc::new(std::cell::Cell::new(false));
        let observed = cancelled.clone();
        s.on_cancel_update(move || observed.set(true));
        s.set_release_busy(true);
        s.invoke_dismiss_release();
        assert!(cancelled.get());
        assert!(!s.get_release_modal() && !s.get_release_busy());
        s.invoke_accept_release();
        assert!(!s.get_release_busy());
        s.set_release_version("1.0.0".into());
        s.set_release_required(true);
        s.invoke_dismiss_release();
        assert_eq!(s.get_release_version(), "1.0.0");
    }
}
