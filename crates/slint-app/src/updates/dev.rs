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
struct Pending {
    staged: Staged,
    build: u64,
    restart: bool,
}

#[cfg(any(windows, target_os = "macos"))]
thread_local! {
    static INSTALL: std::cell::RefCell<Option<Pending>> = const { std::cell::RefCell::new(None) };
}

// Spawning setup doesn't mean setup succeeded. Remember only the expected
// build, never an executable path or a locally supplied checksum.
#[cfg(any(windows, target_os = "macos"))]
const ATTEMPT: &str = "dev-update-attempt";

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn finish(state: &std::path::Path) -> std::io::Result<()> {
    let Some(pending) = INSTALL.take() else {
        return Ok(());
    };
    let result = attempt(state, &pending);
    // Restart now has to bring back the old build when the new one cannot be
    // installed. An ordinary Quit stays closed.
    #[cfg(any(desktop_updater, test))]
    if result.is_err() && pending.restart {
        crate::RESTART.set(true);
    }
    result
}

#[cfg(any(windows, target_os = "macos"))]
fn attempt(state: &std::path::Path, pending: &Pending) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(state)?;
    write!(file, "{}", pending.build)?;
    file.persist(state.join(ATTEMPT))?;
    super::desktop_dev::install(pending.staged.verified_path()?, pending.restart)
}

#[cfg(any(windows, target_os = "macos"))]
fn install_failed(state: &std::path::Path, current: u64) -> bool {
    let path = state.join(ATTEMPT);
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 20)
    {
        return false;
    }
    let expected = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let _ = std::fs::remove_file(path);
    expected.is_some_and(|build| build > current)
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
    super::run(app, async move {
        #[cfg(not(target_os = "ios"))]
        dev_package::clean(&state);
        #[cfg(target_os = "ios")]
        let _ = state;
        #[cfg(any(windows, target_os = "macos"))]
        let mut last_attempt_failed = install_failed(&state, current);
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut last_attempt_failed = false;
        loop {
            // Reuse the download retry schedule and always recheck the signed
            // feed. A previous attempt never authorizes running a leftover file.
            let retry_install = std::mem::take(&mut last_attempt_failed);
            let result = if retry_install {
                Err("Dev update did not install".into())
            } else {
                dev_feed::check(current, package).await
            };
            let failed = if let Ok(Some(update)) = result {
                let build = update.build;
                #[cfg(target_os = "macos")]
                let manual_install = !super::desktop_dev::can_replace_bundle();
                #[cfg(not(target_os = "macos"))]
                let manual_install = cfg!(target_os = "ios");
                if manual_install {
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
                            let _ = crate::platform::open_link(&url);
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
                        }
                    }
                }
                // Both a manual offer and successful staging leave the loop.
                true
            } else {
                result.is_err()
            };
            let request = manual.clone();
            let queue = engine.clone();
            if weak
                .upgrade_in_event_loop(move |app| {
                    let result = if failed {
                        Err("Dev update unavailable".into())
                    } else {
                        Ok(None)
                    };
                    super::checked(&app, queue, result, false, request);
                    if retry_install {
                        app.global::<Session>()
                            .set_update_title("Update failed".into());
                    }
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
fn ready(app: &App, _engine: Engine, staged: Staged, build: u64) {
    INSTALL.set(Some(Pending {
        staged,
        build,
        restart: false,
    }));
    let s = app.global::<Session>();
    s.set_update_title("Update downloaded".into());
    s.set_update_status("Restart now".into());
    s.set_update_locked(false);
    let weak = app.as_weak();
    s.on_check_updates(move || {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        // A refused quit must not turn a later ordinary Quit into a restart.
        if !s.get_update_locked() && s.invoke_request_quit() {
            INSTALL.with_borrow_mut(|pending| {
                if let Some(pending) = pending {
                    pending.restart = true;
                }
            });
            s.set_update_locked(true);
            s.set_update_status("Restarting…".into());
        }
    });
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn cancel_restart(app: &App) {
    INSTALL.with_borrow_mut(|pending| {
        if let Some(pending) = pending {
            if std::mem::take(&mut pending.restart) {
                let s = app.global::<Session>();
                s.set_update_locked(false);
                s.set_update_status("Restart now".into());
            }
        }
    });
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

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn only_a_newer_attempted_build_reports_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(ATTEMPT);
        for (marker, failed) in [
            ("122", false),
            ("123", false),
            ("124", true),
            ("garbage", false),
        ] {
            std::fs::write(&path, marker).unwrap();
            assert_eq!(install_failed(dir.path(), 123), failed);
            assert!(!path.exists());
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_failed_install_reopens_the_app_only_after_restart_now() {
        let dir = tempfile::tempdir().unwrap();
        for restart in [false, true] {
            INSTALL.set(Some(Pending {
                staged: Staged {
                    path: dir.path().join("missing"),
                    digest: [0; 32],
                },
                build: 123,
                restart,
            }));
            assert!(finish(dir.path()).is_err());
            assert_eq!(crate::RESTART.take(), restart);
        }
    }

    #[test]
    fn stable_builds_skip_tester_checks() {
        if crate::platform::tester_build() {
            return;
        }
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let app = App::new().unwrap();
        connect(&app, engine, dir.path().to_owned());
        assert!(app.global::<Session>().get_update_status().is_empty());
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn staging_never_opens_a_prompt_or_requests_quit() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let app = App::new().unwrap();
        let s = app.global::<Session>();
        s.on_request_quit(|| panic!("staging requested quit"));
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
            assert_eq!(s.get_update_title(), "Update downloaded");
            assert_eq!(s.get_update_status(), "Restart now");
            assert!(!s.get_update_locked());
            let restart = || INSTALL.with_borrow(|p| p.as_ref().unwrap().restart);
            assert!(!restart());
            s.on_request_quit(|| false);
            s.invoke_check_updates();
            assert!(!restart() && !s.get_update_locked());
            s.on_request_quit(|| true);
            s.invoke_check_updates();
            assert!(restart() && s.get_update_locked());
            s.on_request_quit(|| panic!("duplicate restart"));
            s.invoke_check_updates();
            cancel_restart(&app);
            assert!(!restart() && !s.get_update_locked());
            assert_eq!(s.get_update_status(), "Restart now");
            assert!(finish(dir.path()).is_err());
            finish(dir.path()).unwrap();
            assert!(install_failed(dir.path(), 122));
            assert!(!install_failed(dir.path(), 122));
        }
        #[cfg(target_os = "linux")]
        assert_eq!(s.get_update_title(), "Install update");
    }
}
