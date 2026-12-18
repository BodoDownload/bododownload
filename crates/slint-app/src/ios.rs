use crate::App;
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    ffi::{c_char, CStr, CString},
    path::Path,
};

thread_local! {
    static WINDOW:RefCell<Option<slint::Weak<App>>>=const{RefCell::new(None)};
}
unsafe extern "C" {
    fn bodo_exclude_downloads(path: *const c_char) -> bool;
    fn bodo_scan();
}

fn exclude_from_backup(downloads: &Path) -> std::io::Result<()> {
    let path = CString::new(downloads.as_os_str().as_encoded_bytes())?;
    if !unsafe { bodo_exclude_downloads(path.as_ptr()) } {
        return Err(std::io::Error::other(
            "Could not exclude the downloads folder from backups",
        ));
    }
    Ok(())
}

pub fn connect(app: &App, downloads: &Path, state: &Path) -> std::io::Result<()> {
    exclude_from_backup(downloads)?;
    exclude_from_backup(&state.join("downloads"))?;
    WINDOW.with(|slot| slot.replace(Some(app.as_weak())));
    Ok(())
}

pub fn scan() {
    unsafe { bodo_scan() }
}

#[no_mangle]
unsafe extern "C" fn bodo_scanned(value: *const c_char) {
    let code = unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned();
    let _ = slint::invoke_from_event_loop(move || {
        WINDOW.with(|slot| {
            if let Some(app) = slot.borrow().as_ref().and_then(|w| w.upgrade()) {
                crate::network::scanned(&app, code);
            }
        })
    });
}
