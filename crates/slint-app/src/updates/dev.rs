//! Dev checks are independent of the signed production release feed. Checking,
//! staging and updating Settings never interrupt a transfer or close a window.
#[cfg(not(target_os = "ios"))]
use super::dev_package::{self, Staged};
use super::{dev_feed, App, Session};
use bododownload_engine::Engine;
use slint::ComponentHandle;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Notify;

#[cfg(any(windows, target_os = "macos"))]
thread_local! {
    static INSTALL: std::cell::RefCell<Option<Staged>> = const { std::cell::RefCell::new(None) };
}

// Called after the event loop, engine and single-instance owner have stopped.
// On failure respect the user's Quit and try again on a future launch.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn finish() -> std::io::Result<()> {
    if let Some(staged) = INSTALL.take() {
        super::desktop_dev::install(staged.verified_path()?)?;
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
    if !crate::platform::tester_build() || current == 0 {
        return;
    }
    #[cfg(target_os = "android")]
    let install = Arc::new(crate::android::background_dev_installer());
    let weak = app.as_weak();
    let manual = Arc::new(Notify::new());
    super::checking(app);
    tokio::spawn(async move {
        #[cfg(not(target_os = "ios"))]
        dev_package::clean(&state);
        #[cfg(target_os = "ios")]
        let _ = state;
        loop {
            let result = dev_feed::check(current, package).await;
            let mut failed = result.is_err();
            if let Ok(Some(update)) = result {
                let build = update.build;
                #[cfg(target_os = "ios")]
                {
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        let s = app.global::<Session>();
                        s.set_update_locked(false);
                        s.set_update_title("View build".into());
                        s.set_update_status(format!("Dev {build}").into());
                        let url = format!(
                            "https://github.com/BodoDownload/bododownload/actions/runs/{}",
                            update.run
                        );
                        s.on_check_updates(move || {
                            let _ = super::open(&url);
                        });
                    });
                    break;
                }
                #[cfg(not(target_os = "ios"))]
                {
                    if weak
                        .upgrade_in_event_loop(|app| {
                            app.global::<Session>()
                                .set_update_status("Downloading…".into());
                        })
                        .is_err()
                    {
                        break;
                    }
                    match dev_package::download(update, state.clone()).await {
                        Ok(staged) => {
                            #[cfg(target_os = "android")]
                            let background = staged.clone();
                            let owner = engine.clone();
                            if weak
                                .upgrade_in_event_loop(move |app| ready(&app, owner, staged, build))
                                .is_err()
                            {
                                break;
                            }
                            #[cfg(target_os = "android")]
                            background_update(engine, background, install).await;
                            break;
                        }
                        Err(error) => {
                            eprintln!("Cannot stage Dev build {build}: {error}");
                            failed = true;
                        }
                    }
                }
            }
            let request = manual.clone();
            let queue = engine.clone();
            if weak
                .upgrade_in_event_loop(move |app| {
                    let result = if failed {
                        Err("Dev update unavailable".into())
                    } else {
                        Ok(None)
                    };
                    super::checked(&app, queue, result, request);
                })
                .is_err()
            {
                break;
            }
            let delay = Duration::from_secs(if failed { 600 } else { 1800 });
            let _ = tokio::time::timeout(delay, manual.notified()).await;
            if weak
                .upgrade_in_event_loop(|app| super::checking(&app))
                .is_err()
            {
                break;
            }
        }
    });
}

#[cfg(any(windows, target_os = "macos"))]
fn ready(app: &App, _engine: Engine, staged: Staged, _build: u64) {
    INSTALL.set(Some(staged));
    let s = app.global::<Session>();
    s.set_update_locked(true);
    s.set_update_status("Ready on quit".into());
}

#[cfg(target_os = "android")]
async fn background_update(
    engine: Engine,
    package: Staged,
    install: Arc<impl Fn(&std::path::Path, &[u8; 32]) -> Option<bool> + Send + Sync + 'static>,
) {
    // Slint may be asleep while Android is in the background. Java defers if
    // visible, and checks visibility again just before PackageInstaller.commit.
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        if engine.has_running_transfers() || engine.has_transfer_work() {
            continue;
        }
        let engine = engine.clone();
        let apk = package.clone();
        let install = install.clone();
        let attempt = tokio::task::spawn_blocking(move || {
            engine.suspend_dispatch();
            let result = if engine.has_running_transfers() || engine.has_transfer_work() {
                None
            } else {
                install(&apk.path, &apk.digest)
            };
            engine.resume_dispatch();
            result
        })
        .await;
        // Visible means defer. OS refusal leaves only the explicit action.
        if !matches!(attempt, Ok(None)) {
            break;
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn ready(app: &App, engine: Engine, staged: Staged, build: u64) {
    let s = app.global::<Session>();
    s.set_update_locked(false);
    s.set_update_title("Install update".into());
    s.set_update_status(format!("Dev {build}").into());
    let weak = app.as_weak();
    s.on_check_updates(move || {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if s.get_update_locked() {
            return;
        }
        if s.get_busy()
            || s.get_accepting()
            || engine.has_running_transfers()
            || engine.has_transfer_work()
        {
            s.set_update_status("Finish downloads".into());
            return;
        }
        s.set_update_locked(true);
        s.set_update_status("Verifying…".into());
        let weak = app.as_weak();
        let staged = staged.clone();
        let engine = engine.clone();
        tokio::task::spawn_blocking(move || {
            let path = staged
                .verified_path()
                .ok()
                .filter(|_| !engine.has_running_transfers() && !engine.has_transfer_work());
            #[cfg(target_os = "linux")]
            let opened = path.is_some_and(|p| super::desktop_dev::install(p).is_ok());
            #[cfg(target_os = "android")]
            let path = path.map(std::path::Path::to_owned);
            let _ = weak.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                #[cfg(target_os = "android")]
                let opened = path.as_deref().is_some_and(|path| {
                    !s.get_busy()
                        && !s.get_accepting()
                        && !engine.has_running_transfers()
                        && !engine.has_transfer_work()
                        && crate::android::install_dev_update(path)
                });
                s.set_update_locked(false);
                s.set_update_status(
                    if opened {
                        format!("Dev {build}")
                    } else {
                        "Try again".into()
                    }
                    .into(),
                );
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_never_opens_a_prompt_or_requests_quit() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let app = App::new().unwrap();
        let s = app.global::<Session>();
        s.on_request_quit(|| panic!("staging requested quit"));
        if !crate::platform::tester_build() {
            connect(&app, engine.clone(), dir.path().to_owned());
            assert!(s.get_update_status().is_empty());
        }
        super::super::checking(&app);
        s.set_active(2);
        ready(
            &app,
            engine,
            Staged {
                path: dir.path().join("missing"),
                digest: [0; 32],
            },
            123,
        );
        assert!(!s.get_release_modal() && s.get_release_version().is_empty());
        assert_eq!(s.get_active(), 2);
        #[cfg(any(windows, target_os = "macos"))]
        {
            assert_eq!(s.get_update_status(), "Ready on quit");
            assert!(finish().is_err());
            finish().unwrap();
        }
        #[cfg(target_os = "linux")]
        assert_eq!(s.get_update_title(), "Install update");
    }
}
