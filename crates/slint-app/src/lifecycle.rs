//! A window can hide without shutting down. Only explicit quit drains work and exits.
use crate::{App, Session};
use bododownload_engine::{DownloadState, Engine};
use slint::{CloseRequestResponse, ComponentHandle, Model};
use std::time::Duration;

/// Measure every text again. Slint 1.19 forgets its measurements when a window loses its surface:
/// Android does that in the background, Wayland when a window hides. Whatever took its size from
/// a text then keeps that size when the text changes. Every measurement also reads the scale
/// factor, so changing it reaches them all. Remove this once Slint includes
/// https://github.com/slint-ui/slint/pull/15414.
pub(crate) fn remeasure(window: &slint::Window) {
    use slint::platform::WindowEvent::ScaleFactorChanged;
    let scale_factor = window.scale_factor();
    for scale_factor in [scale_factor.next_up(), scale_factor] {
        let _ = window.dispatch_event_with_result(ScaleFactorChanged { scale_factor });
    }
}

/// Show a window that may have been hidden.
pub(crate) fn open<T: ComponentHandle>(app: &T) -> Result<(), slint::PlatformError> {
    remeasure(app.window());
    app.show()
}

/// Bring a hidden or minimized window to the front.
pub(crate) fn show(app: &App) {
    #[cfg(target_os = "macos")]
    crate::macos::show(app);
    #[cfg(any(windows, target_os = "linux"))]
    crate::platform::present(app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = open(app);
}

pub(crate) fn connect(app: &App, engine: &Engine, native: bool) {
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = native;
    let weak = app.as_weak();
    let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Set for a minute after a timeout. Another Quit then leaves unfinished work behind.
    let impatient = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quit_engine = engine.clone();
    let warned = std::cell::Cell::new(None::<std::time::Instant>);
    app.global::<Session>().on_request_quit(move || {
        // The first request is still at work. It also answers this one if it is refused.
        if closing.load(std::sync::atomic::Ordering::Acquire) {
            return true;
        }
        if let Some(app) = weak.upgrade() {
            let s = app.global::<Session>();
            if s.get_busy() || s.get_accepting() {
                return false;
            }
            // Sending a large file takes hours. Only a second Quit within a minute stops it.
            if !s.get_sending().is_empty() {
                let last = warned.replace(Some(std::time::Instant::now()));
                if last.is_none_or(|last| last.elapsed() > Duration::from_secs(60)) {
                    show(&app);
                    s.invoke_act(
                        crate::ActionId::Notify,
                        "A download is still being sent to a paired device. Quit again to stop it."
                            .into(),
                    );
                    return false;
                }
                s.invoke_stop_sending();
            }
        }
        closing.store(true, std::sync::atomic::Ordering::Release);
        // Freeze dispatch before the idle check so a queued transfer cannot
        // start between the user's Quit and the final installer handoff.
        quit_engine.suspend_dispatch();
        let done = weak.upgrade().is_none_or(|app| {
            let s = app.global::<Session>();
            s.set_removal_failed(false);
            settled(&app) && !s.get_removal_failed()
        });
        if done && !quit_engine.has_running_transfers() {
            if slint::quit_event_loop().is_ok() {
                return true;
            }
            closing.store(false, std::sync::atomic::Ordering::Release);
            quit_engine.resume_dispatch();
            return false;
        }
        let closing = closing.clone();
        let impatient = impatient.clone();
        let workers = quit_engine.clone();
        let weak = weak.clone();
        tokio::spawn(async move {
            let hurry = impatient.load(std::sync::atomic::Ordering::Acquire);
            // Downloads keep running until nothing else can refuse the quit.
            let mut settled = if hurry {
                Settled::Yes
            } else {
                settle(&weak).await
            };
            let mut stopped = settled == Settled::Yes && checkpoint(&workers).await;
            // The window still takes links and removals while the downloads stop.
            if stopped && !hurry {
                settled = settle(&weak).await;
                stopped = settled == Settled::Yes;
            }
            let late = settled == Settled::Late;
            impatient.store(late, std::sync::atomic::Ordering::Release);
            let _ = weak.upgrade_in_event_loop(move |app| {
                if stopped && slint::quit_event_loop().is_ok() {
                    return;
                }
                #[cfg(all(
                    dev_updater,
                    feature = "production",
                    any(windows, target_os = "macos")
                ))]
                crate::updates::dev::cancel_restart(&app);
                // A later ordinary Quit must stay closed.
                #[cfg(any(desktop_updater, test))]
                crate::RESTART.set(false);
                closing.store(false, std::sync::atomic::Ordering::Release);
                workers.resume_dispatch();
                #[cfg(target_os = "macos")]
                crate::macos::quit_refused();
                show(&app);
                let reason = match settled {
                    // The queue already explained a failed removal.
                    Settled::Failed => return,
                    Settled::Late => {
                        "Some links or removals are not finished. Close again to quit anyway."
                    }
                    Settled::Yes => "Could not safely stop all downloads. Try closing again.",
                };
                app.global::<Session>()
                    .invoke_act(crate::ActionId::Notify, reason.into());
            });
            if late {
                tokio::time::sleep(Duration::from_secs(60)).await;
                impatient.store(false, std::sync::atomic::Ordering::Release);
            }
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

/// The queue journal does not hold links that are still being added, and it
/// brings back removals that have not finished. Links with an error only need the user.
fn settled(app: &App) -> bool {
    let s = app.global::<Session>();
    let removed = s.invoke_finish_removal();
    removed && !s.get_pending().iter().any(|p| p.error.is_empty())
}

#[derive(Clone, Copy, PartialEq)]
enum Settled {
    Yes,
    /// A removal failed, so the person has to look at it first.
    Failed,
    Late,
}

async fn settle(weak: &slint::Weak<App>) -> Settled {
    let wait = async {
        loop {
            let (send, state) = tokio::sync::oneshot::channel();
            let asked = weak.upgrade_in_event_loop(move |app| {
                let done = settled(&app);
                let failed = app.global::<Session>().get_removal_failed();
                let _ = send.send(done.then_some(if failed {
                    Settled::Failed
                } else {
                    Settled::Yes
                }));
            });
            // Without a window there is nothing left to wait for.
            if asked.is_err() {
                return Settled::Yes;
            }
            match state.await {
                Ok(Some(state)) => return state,
                Ok(None) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(_) => return Settled::Yes,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .unwrap_or(Settled::Late)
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

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_backend_testing::ElementHandle;
    use i_slint_renderer_femtovg::{FemtoVGOpenGLRenderer, FemtoVGRendererExt};
    use slint::platform::{Platform, Renderer, WindowAdapter, WindowEvent};
    use slint::{LogicalSize, PhysicalSize, PlatformError, Window};
    use std::{cell::Cell, rc::Rc};

    /// A window with the renderer of Android and the desktops. Measuring text needs no graphics.
    struct Hidden(Window, FemtoVGOpenGLRenderer);
    impl WindowAdapter for Hidden {
        fn window(&self) -> &Window {
            &self.0
        }
        fn size(&self) -> PhysicalSize {
            PhysicalSize::new(390, 844)
        }
        fn renderer(&self) -> &dyn Renderer {
            &self.1
        }
    }
    struct Fixture(Rc<Hidden>, Rc<Cell<Duration>>);
    impl Platform for Fixture {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
        fn duration_since_start(&self) -> Duration {
            self.1.get()
        }
    }

    #[test]
    fn a_message_fits_after_the_window_lost_its_surface() {
        let window = Rc::new_cyclic(|window: &std::rc::Weak<Hidden>| {
            Hidden(
                Window::new(window.clone()),
                FemtoVGRendererExt::new_suspended(),
            )
        });
        let clock = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Fixture(window.clone(), clock.clone()))).unwrap();
        let app = App::new().unwrap();
        app.window().dispatch_event(WindowEvent::Resized {
            size: LogicalSize::new(390., 844.),
        });
        let session = app.global::<Session>();
        let message = "Paste an HTTP or HTTPS link.";
        let shown = |text: &str| {
            session.invoke_announce(text.into(), false);
            for _ in 0..4 {
                clock.set(clock.get() + Duration::from_millis(500));
                slint::platform::update_timers_and_animations();
            }
            ElementHandle::find_by_accessible_label(&app, text)
                .map(|label| label.size().width)
                .fold(f32::INFINITY, f32::min)
        };
        let expected = shown(message);
        assert!((150.0..390.).contains(&expected), "{expected}");
        let short = shown("OK");
        assert!(short < expected);

        // The renderer does this when the surface goes away.
        window.renderer().text_layout_cache().unwrap().clear_all();
        remeasure(app.window());
        assert_eq!(shown(message), expected);
        assert_eq!(app.window().scale_factor(), 1.);
    }
}
