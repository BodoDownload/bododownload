use crate::{queue::actions::pausable, App, Session};
use bododownload_engine::{DownloadState, Engine};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    ffi::{c_char, CStr, CString},
    time::Duration,
};

thread_local! {
    static MENU: RefCell<Option<(slint::Weak<App>, Engine)>> = const { RefCell::new(None) };
}

unsafe extern "C" {
    fn bodo_tray_install(bytes: *const u8, length: usize);
    fn bodo_tray_set(speed: *const c_char, remaining: *const c_char, active: bool, pause: bool);
    fn bodo_tray_row(title: *const c_char, id: *const c_char, enabled: bool);
    fn bodo_app_front();
    fn bodo_notify(title: *const c_char, body: *const c_char);
    fn bodo_quit_refused();
}

pub fn notify(title: &str, body: &str) {
    if let (Ok(title), Ok(body)) = (CString::new(title), CString::new(body)) {
        // Both strings are copied into the native request before this call returns.
        unsafe { bodo_notify(title.as_ptr(), body.as_ptr()) };
    }
}

pub fn connect(app: &App, engine: Engine) {
    let weak = app.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if weak.upgrade().is_none() {
            return;
        }
        MENU.with(|slot| slot.replace(Some((weak, engine))));
        let icon = include_bytes!("../../../design/brand/tray-icon.svg");
        unsafe {
            bodo_tray_install(icon.as_ptr(), icon.len());
        }
    });
}

/// Tell the Dock or a logout that the app stays open. Does nothing if neither asked.
pub fn quit_refused() {
    unsafe { bodo_quit_refused() };
}

pub fn show(app: &App) {
    let _ = crate::lifecycle::open(app);
    app.window().set_minimized(false);
    unsafe {
        bodo_app_front();
    }
}

// AppKit invokes menu actions on the main thread inside a nested tracking loop.
// Enqueue UI work so Slint can finish handling the current native event.
#[no_mangle]
unsafe extern "C" fn bodo_action(command: *const c_char, argument: *const c_char) {
    let Some((weak, _)) = MENU.with(|s| s.borrow().clone()) else {
        return;
    };
    let cmd = unsafe { CStr::from_ptr(command) }
        .to_string_lossy()
        .into_owned();
    let arg = unsafe { CStr::from_ptr(argument) }
        .to_string_lossy()
        .into_owned();
    let _ = weak.upgrade_in_event_loop(move |app| {
        let s = app.global::<Session>();
        match cmd.as_str() {
            "open" => show(&app),
            "paste" => {
                show(&app);
                let link = arg.trim();
                if let Ok(links) = crate::links::review::parse(link) {
                    s.set_shared_link(
                        links
                            .iter()
                            .map(|u| u.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                            .into(),
                    );
                    s.invoke_open_shared();
                } else if !s.get_opened() && !s.get_busy() {
                    s.invoke_options();
                }
            }
            "quit" => {
                s.invoke_request_quit();
            }
            // The Dock, or macOS when the user logs out. Show what still needs an answer.
            "system-quit" => {
                if !s.invoke_request_quit() {
                    quit_refused();
                    show(&app);
                }
            }
            "pause" => s.invoke_act(crate::ActionId::Pause, arg.into()),
            "pause-all" => s.invoke_act(crate::ActionId::PauseAll, arg.into()),
            _ => (),
        }
    });
}

fn speed(bytes: u64) -> String {
    for (scale, unit) in [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "KB")] {
        if bytes >= scale {
            return format!("{:.1} {unit}/s", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B/s")
}

fn time(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[no_mangle]
extern "C" fn bodo_fill_menu() {
    let Some((_, engine)) = MENU.with(|s| s.borrow().clone()) else {
        return;
    };
    let rows = engine.active_transfers();
    let total = rows
        .iter()
        .fold(0u64, |sum, row| sum.saturating_add(row.speed_bps));
    let eta = rows.iter().try_fold(0, |longest, row| {
        let left = row.total_bytes?.saturating_sub(row.bytes_written);
        (row.speed_bps > 0).then(|| longest.max(left.div_ceil(row.speed_bps)))
    });
    let rate = CString::new(if rows.is_empty() {
        "No active downloads".to_owned()
    } else {
        format!("Speed: {}", speed(total))
    })
    .unwrap();
    let remaining = if rows.is_empty() {
        "—".to_owned()
    } else {
        eta.map(time).unwrap_or_else(|| "Estimating…".into())
    };
    let remaining = CString::new(format!("Time remaining: {remaining}")).unwrap();
    unsafe {
        bodo_tray_set(
            rate.as_ptr(),
            remaining.as_ptr(),
            !rows.is_empty(),
            rows.iter().any(pausable),
        );
    }
    for item in rows {
        let enabled = pausable(&item);
        let action = match item.state {
            DownloadState::Pausing => "Pausing",
            DownloadState::Finalizing => "Finishing",
            _ => "Pause",
        };
        if let (Ok(title), Ok(id)) = (
            CString::new(format!("{action} {}", item.file_name)),
            CString::new(item.id),
        ) {
            unsafe {
                bodo_tray_row(title.as_ptr(), id.as_ptr(), enabled);
            }
        }
    }
}

/// winit can blur a window through two private CoreGraphics calls, and App Review rejects any app
/// that imports them. Nothing here asks for a blur, so the store build brings its own.
#[cfg(feature = "mac-app-store")]
mod private_blur {
    use std::ffi::c_void;

    #[no_mangle]
    extern "C" fn CGSMainConnectionID() -> *mut c_void {
        std::ptr::null_mut()
    }

    #[no_mangle]
    extern "C" fn CGSSetWindowBackgroundBlurRadius(_: *mut c_void, _: isize, _: i64) -> i32 {
        0
    }
}
