use bododownload_engine::Result as EngineResult;
use std::io;
use std::path::{Path, PathBuf};

// The development installer has its own profile and never follows the stable feed.
pub fn tester_build() -> bool {
    env!("BODO_APP_ID") == "com.bododownload.client.dev"
}

pub const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn directories() -> io::Result<(PathBuf, PathBuf)> {
    #[cfg(any(debug_assertions, not(feature = "production")))]
    // The development client must never compete with the installed app for its queue lock.
    if let Some(root) = std::env::var_os("BODODOWNLOAD_DEV_DATA_DIR") {
        let state = PathBuf::from(root);
        return Ok((state.clone(), state.join("downloads")));
    }
    let state =
        dirs::data_local_dir().ok_or_else(|| io::Error::other("No application data directory"))?;
    let downloads = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|p| p.join("Downloads")))
        .ok_or_else(|| io::Error::other("No Downloads directory"))?;
    let id = if cfg!(all(feature = "production", not(debug_assertions))) {
        env!("BODO_APP_ID")
    } else {
        "com.bododownload.client.slint"
    };
    Ok((state.join(id), downloads))
}

#[cfg(target_os = "ios")]
pub fn directories() -> io::Result<(PathBuf, PathBuf)> {
    let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("No iOS container"))?;
    let home = PathBuf::from(home);
    let state = home.join("Library/Application Support");
    #[cfg(feature = "production")]
    let state = state.join(env!("BODO_APP_ID"));
    Ok((state, home.join("Documents")))
}

#[cfg(target_os = "android")]
pub fn directories() -> io::Result<(PathBuf, PathBuf)> {
    let state = ANDROID
        .with(|app| app.borrow().as_ref().and_then(|a| a.internal_data_path()))
        .ok_or_else(|| io::Error::other("No private app storage"))?;
    // NativeActivity.internalDataPath is getFilesDir(). Tauri used getDataDir().
    #[cfg(feature = "production")]
    let state = state
        .parent()
        .filter(|_| state.ends_with("files"))
        .ok_or_else(|| io::Error::other("Unexpected Android storage location"))?
        .to_owned();
    Ok((state.clone(), state.join("downloads")))
}

#[cfg(target_os = "android")]
thread_local! {
    pub static ANDROID: std::cell::RefCell<Option<slint::android::AndroidApp>> = const { std::cell::RefCell::new(None) };
}

pub fn trash(path: &Path) -> EngineResult<()> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // The default asks Finder through automation, which needs a permission of its own.
        let mut context = trash::TrashContext::new();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path).map_err(io::Error::other)?;
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    trash::delete(path).map_err(io::Error::other)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    std::fs::remove_file(path)?;
    Ok(())
}

/// Record that a file came from the internet, as browsers do. Windows and macOS then check
/// an app or installer before it first opens.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn mark_download(path: &Path) {
    #[cfg(windows)]
    {
        // Drives without named streams refuse this. The file itself is unaffected.
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    // The system marks every file that a sandboxed app creates.
    #[cfg(all(target_os = "macos", not(feature = "mac-app-store")))]
    {
        unsafe extern "C" {
            fn bodo_quarantine(file: *const std::ffi::c_char);
        }
        if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) {
            // SAFETY: the path ends in NUL and the call copies it.
            unsafe { bodo_quarantine(path.as_ptr()) };
        }
    }
    #[cfg(any(target_os = "linux", feature = "mac-app-store"))]
    let _ = path;
}

/// Ask for a folder. `done` runs on the event loop. The Linux dialog blocks the thread that waits
/// for it, so there the answer arrives after this returns.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn pick_folder(
    app: &crate::App,
    current: &str,
    done: impl FnOnce(&crate::App, Result<Option<std::path::PathBuf>, String>) + Send + 'static,
) {
    #[cfg(not(target_os = "macos"))]
    use slint::ComponentHandle;
    #[cfg(not(target_os = "linux"))]
    {
        let dialog = rfd::FileDialog::new().set_directory(current);
        // Without an owner the dialog can open behind this window.
        #[cfg(windows)]
        let dialog = dialog.set_parent(&app.window().window_handle());
        let folder = dialog.pick_folder();
        #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
        if let Some(folder) = &folder {
            let kept = crate::FOLDERS.with(|slot| {
                slot.get()
                    .ok_or("Folder access unavailable.")?
                    .remember(folder.to_string_lossy().as_ref())
            });
            if let Err(error) = kept {
                return done(app, Err(error.to_string()));
            }
        }
        done(app, Ok(folder));
    }
    #[cfg(target_os = "linux")]
    {
        thread_local! {
            static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        if OPEN.replace(true) {
            return done(app, Ok(None));
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_directory(current)
            .set_parent(&app.window().window_handle())
            .pick_folder();
        let weak = app.as_weak();
        tokio::spawn(async move {
            let folder = dialog.await.map(|folder| folder.path().to_owned());
            let _ = weak.upgrade_in_event_loop(move |app| {
                OPEN.set(false);
                done(&app, Ok(folder));
            });
        });
    }
}

/// Bring a window that is hidden, minimized or covered to the front. Call this only for
/// something the user just did.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub fn present<T: slint::ComponentHandle>(app: &T) {
    use slint::winit_030::WinitWindowAccessor;
    let _ = crate::lifecycle::open(app);
    app.window().set_minimized(false);
    app.window()
        .with_winit_window(|window| window.focus_window());
}

/// Open one of our own pages, or an update, in the browser or the store.
pub fn open_link(url: &str) -> io::Result<()> {
    if !url.starts_with("https://") {
        return Err(io::Error::other("Expected a secure link"));
    }
    #[cfg(target_os = "android")]
    crate::android::dispatch("link", url);
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn bodo_open_link(url: *const std::ffi::c_char);
        }
        let value = std::ffi::CString::new(url)?;
        // SAFETY: the value ends in NUL and the call copies it.
        unsafe { bodo_open_link(value.as_ptr()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    webbrowser::open(url)?;
    Ok(())
}

/// Run a system helper and report it if it fails at once. Some Linux file managers stay in
/// the foreground, so neither the caller nor Quit may wait for the helper to finish.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launch(command: &mut std::process::Command, patience: std::time::Duration) -> io::Result<bool> {
    let mut child = command.spawn()?;
    let (send, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(child.wait());
    });
    ended
        .recv_timeout(patience)
        .map_or(Ok(true), |status| status.map(|status| status.success()))
}

/// Explorer splits its arguments at commas unless the path itself is quoted.
#[cfg(any(windows, test))]
fn select_argument(path: &str) -> String {
    format!("/select,\"{path}\"")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(select_argument(&shell_path(path)))
            .spawn()?;
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = std::process::Command::new("/usr/bin/open");
            command.arg("-R").arg(path);
            command
        };
        #[cfg(target_os = "linux")]
        let mut command = {
            let folder = path
                .parent()
                .ok_or_else(|| io::Error::other("No parent folder"))?;
            let mut command = std::process::Command::new("xdg-open");
            command.arg(folder);
            command
        };
        if !launch(&mut command, std::time::Duration::from_millis(300))? {
            return Err(io::Error::other("Could not open this folder."));
        }
    }
    Ok(())
}

pub fn reduced_motion() -> bool {
    #[cfg(target_os = "android")]
    return crate::android::motion();
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.universalaccess", "reduceMotion"])
        .output()
    {
        return out.status.success() && out.stdout.starts_with(b"1");
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, data: *mut i32, flags: u32) -> i32;
        }
        let mut enabled = 1;
        // SPI_GETCLIENTAREAANIMATION writes a BOOL into data.
        if unsafe { SystemParametersInfoW(0x1042, 0, &mut enabled, 0) } != 0 {
            return enabled == 0;
        }
    }
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn bodo_reduce_motion() -> bool;
        }
        return unsafe { bodo_reduce_motion() };
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    false
}

#[cfg(windows)]
fn shell_path(path: &Path) -> String {
    let name = path.to_string_lossy();
    if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned()
    }
}

#[cfg(not(target_os = "android"))]
pub fn open_file(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn bodo_open_file(file: *const std::ffi::c_char);
        }
        let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
        // UIKit retains the URL, not the borrowed C string.
        unsafe {
            bodo_open_file(path.as_ptr());
        }
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let name: Vec<u16> = shell_path(path).encode_utf16().chain([0]).collect();
        // Pass an absolute file to the system association, never a shell command.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                null(),
                name.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            return Err(io::Error::other(
                "Could not open this file. Check its default app.",
            ));
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let program = if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "xdg-open"
        };
        if !launch(
            std::process::Command::new(program).arg(path),
            std::time::Duration::from_secs(5),
        )? {
            return Err(io::Error::other(
                "Could not open this file. Check its default app.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_receives_a_path_with_commas_as_one_argument() {
        assert_eq!(
            select_argument(r"C:\Files\One, two.zip"),
            r#"/select,"C:\Files\One, two.zip""#
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_system_helper_that_stays_open_never_blocks_the_app() {
        use std::{process::Command, time::Duration};
        let started = std::time::Instant::now();
        assert!(launch(Command::new("sleep").arg("20"), Duration::from_millis(50)).unwrap());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!launch(&mut Command::new("false"), Duration::from_secs(5)).unwrap());
        assert!(launch(&mut Command::new("no-such-helper"), Duration::ZERO).is_err());
    }

    #[cfg(all(target_os = "macos", not(feature = "mac-app-store")))]
    #[test]
    fn finished_files_are_marked_as_downloaded() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("Setup file.dmg");
        std::fs::write(&file, b"image").unwrap();
        mark_download(&file);
        let output = std::process::Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(&file)
            .output()
            .unwrap();
        let mark = String::from_utf8(output.stdout).unwrap();
        assert!(mark.contains("BodoDownload"), "{mark}");
    }
}
