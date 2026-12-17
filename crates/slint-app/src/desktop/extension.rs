use super::{browsers, App, Session};
use slint::ComponentHandle;
use std::{io, path::PathBuf};

const FALLBACK: &str = "https://bododownload.com/#browser-extension";

fn listing(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://chromewebstore.google.com/detail/")?;
    let id = path.trim_end_matches('/').rsplit('/').next()?;
    (!path.contains(['?', '#', '\\'])
        && format!("chrome-extension://{id}/") == crate::browser_host::STORE_ORIGIN)
        .then_some(url)
}

fn store() -> Option<&'static str> {
    option_env!("BODODOWNLOAD_CHROME_STORE_URL").and_then(listing)
}

// Tauri bundles the extension as a resource next to the executable (Windows),
// in Contents/Resources (macOS) or under /usr/lib/<executable> (Debian).
fn folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    #[cfg(target_os = "macos")]
    let root = bin.parent()?.join("Resources");
    #[cfg(windows)]
    let root = bin.to_owned();
    #[cfg(target_os = "linux")]
    let root = bin.parent()?.join("lib").join(exe.file_name()?);
    let path = root.join("BodoDownload Extension");
    path.join("manifest.json").is_file().then_some(path)
}

pub(super) fn refresh(app: &App, report_error: bool) {
    if cfg!(feature = "mac-app-store") {
        return;
    }
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let setup = browsers::register();
        let path = folder().unwrap_or_default();
        let _ = weak.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            match setup {
                Ok(info) => {
                    let names = &info.browsers;
                    let text = match names.split_last() {
                        None => "Open your browser once, then reopen Settings.".to_owned(),
                        Some((last, [])) => format!("Works with {last}"),
                        Some((last, others)) => {
                            format!("Works with {} and {last}", others.join(", "))
                        }
                    };
                    s.set_browsers(text.into());
                    s.set_extension_folder(
                        path.to_string_lossy().trim_start_matches(r"\\?\").into(),
                    );
                    s.set_extension_store(store().is_some());
                }
                Err(e) if report_error => s.invoke_act("error".into(), e.to_string().into()),
                Err(e) => eprintln!("Could not register the browser host: {e}"),
            }
        });
    });
}

pub(super) fn open(show_folder: bool) -> io::Result<()> {
    if cfg!(feature = "mac-app-store") {
        return Err(io::Error::other(
            "Browser integration is unavailable in this edition.",
        ));
    }
    if show_folder {
        let path =
            folder().ok_or_else(|| io::Error::other("The browser extension folder is missing."))?;
        crate::platform::reveal(&path)
    } else {
        webbrowser::open(store().unwrap_or(FALLBACK))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn store_listing_matches_the_native_host_origin() {
        let url = "https://chromewebstore.google.com/detail/bododownload/kkeibjlcjfamjfmbkabdkfihmlebfkjc";
        assert_eq!(listing(url), Some(url));
        assert_eq!(listing(&format!("{url}#fragment")), None);
        assert_eq!(listing(&url.replace("kkeibj", "other")), None);
        assert_eq!(listing(&url.replace("google.com", "example.com")), None);
    }
}
