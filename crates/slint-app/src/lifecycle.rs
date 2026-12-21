//! A window can hide without shutting down. Only explicit quit drains work and exits.
use crate::{App, Session};
use bododownload_engine::{DownloadState, Engine};
use slint::{CloseRequestResponse, ComponentHandle};
use std::time::Duration;

pub(crate) fn connect(app: &App, engine: &Engine, native: bool) {
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
    let weak = app.as_weak();
    let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quit_engine = engine.clone();
    app.global::<Session>().on_request_quit(move || {
        if let Some(app) = weak.upgrade() {
            let s = app.global::<Session>();
            if s.get_busy() || s.get_accepting() {
                return false;
            }
            // Quit ends the undo window. Commit confirmed removals before
            // checkpointing, or the deleted rows would return at next launch.
            if s.get_undo() && !s.invoke_finish_removal() {
                return false;
            }
        }
        if closing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return false;
        }
        // Freeze dispatch before the idle check so a queued transfer cannot
        // start between the user's Quit and the final installer handoff.
        quit_engine.suspend_dispatch();
        if !quit_engine.has_running_transfers() {
            if slint::quit_event_loop().is_ok() {
                return true;
            }
            closing.store(false, std::sync::atomic::Ordering::Release);
            quit_engine.resume_dispatch();
            return false;
        }
        let closing = closing.clone();
        let workers = quit_engine.clone();
        let weak = weak.clone();
        tokio::spawn(async move {
            let result = checkpoint(&workers).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                if !result || slint::quit_event_loop().is_err() {
                    #[cfg(all(
                        dev_updater,
                        feature = "production",
                        any(windows, target_os = "macos")
                    ))]
                    crate::updates::dev::cancel_restart(&app);
                    closing.store(false, std::sync::atomic::Ordering::Release);
                    workers.resume_dispatch();
                    let _ = app.show();
                    app.global::<Session>().invoke_act(
                        crate::ActionId::Notify,
                        "Could not safely stop all downloads. Try closing again.".into(),
                    );
                }
            });
        });
        true
    });
    let weak = app.as_weak();
    app.window().on_close_requested(move || {
        let Some(app) = weak.upgrade() else {
            return CloseRequestResponse::HideWindow;
        };
        let s = app.global::<Session>();
        #[cfg(target_os = "macos")]
        if native {
            return CloseRequestResponse::HideWindow;
        }
        #[cfg(windows)]
        if native && crate::windows::installed() {
            return CloseRequestResponse::HideWindow;
        }
        s.invoke_request_quit();
        CloseRequestResponse::KeepWindowShown
    });
}

async fn checkpoint(engine: &Engine) -> bool {
    let Ok(ids) = engine.checkpoint_before_exit() else {
        return false;
    };
    let wait = async {
        while engine.has_running_transfers() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .is_ok()
        && ids.iter().all(|id| match engine.download(id) {
            Ok(d) => {
                matches!(
                    d.state,
                    DownloadState::Paused | DownloadState::Completed | DownloadState::Canceled
                ) && d.error.is_none()
            }
            Err(bododownload_engine::Error::NotFound | bododownload_engine::Error::Removing) => {
                true
            }
            _ => false,
        })
}
