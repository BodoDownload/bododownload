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
    let state = PathBuf::from(home).join("Library/Application Support");
    #[cfg(feature = "production")]
    let state = state.join(env!("BODO_APP_ID"));
    Ok((state.clone(), state.join("downloads")))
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
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    trash::delete(path).map_err(io::Error::other)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    std::fs::remove_file(path)?;
    Ok(())
}

pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .spawn()?;
    #[cfg(target_os = "windows")]
    {
        let name = path.to_string_lossy();
        let file = if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned()
        };
        std::process::Command::new("explorer.exe")
            .arg("/select,")
            .arg(file)
            .spawn()?;
    }
    #[cfg(target_os = "linux")]
    std::process::Command::new("xdg-open")
        .arg(
            path.parent()
                .ok_or_else(|| io::Error::other("No parent folder"))?,
        )
        .spawn()?;
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn bodo_slint_export_file(file: *const std::ffi::c_char);
        }
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
        // The native picker copies the string before dispatching on the main queue.
        unsafe {
            bodo_slint_export_file(name.as_ptr());
        }
    }
    #[cfg(target_os = "android")]
    ANDROID.with(|app| -> io::Result<()> {
        let borrowed = app.borrow();
        let app = borrowed
            .as_ref()
            .ok_or_else(|| io::Error::other("Activity unavailable"))?;
        // The activity reference is owned by android-activity for this entry point.
        let vm =
            unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(io::Error::other)?;
        let mut env = vm.attach_current_thread().map_err(io::Error::other)?;
        let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
        env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let file = env.new_string(path.to_string_lossy())?;
            env.call_method(
                &activity,
                "exportFile",
                "(Ljava/lang/String;)V",
                &[(&file).into()],
            )?;
            Ok(())
        })
        .map_err(io::Error::other)
    })?;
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
