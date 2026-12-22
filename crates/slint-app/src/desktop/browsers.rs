//! Tells Chromium-based browsers where BodoDownload's native messaging host lives, so the
//! extension can reach the installed app. Runs at every start, which keeps the path right
//! after the app moves or updates.

use crate::browser_host::HOST_NAME;
use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Connector {
    /// Browsers that can now reach the app, by display name.
    pub(crate) browsers: Vec<&'static str>,
}

struct Browser {
    name: &'static str,
    /// The browser's config directory, relative to the platform root. On Windows, the
    /// registry path under HKCU\Software where the browser looks for hosts.
    location: &'static str,
    /// Where to look to tell whether the browser is installed, when not `location`.
    detect: Option<&'static str>,
}

const fn browser(name: &'static str, location: &'static str) -> Browser {
    Browser {
        name,
        location,
        detect: None,
    }
}

#[cfg(target_os = "macos")]
const BROWSERS: &[Browser] = &[
    // Registering Opera creates Chrome's folder. Chrome adds this file when it first runs.
    Browser {
        name: "Chrome",
        location: "Google/Chrome",
        detect: Some("Google/Chrome/Local State"),
    },
    browser("Chrome Beta", "Google/Chrome Beta"),
    browser("Chromium", "Chromium"),
    browser("Edge", "Microsoft Edge"),
    browser("Brave", "BraveSoftware/Brave-Browser"),
    browser("Vivaldi", "Vivaldi"),
    browser("Opera", "com.operasoftware.Opera"),
    browser("Opera GX", "com.operasoftware.OperaGX"),
    // Some Opera versions read Chrome's folder instead of their own.
    Browser {
        name: "Opera",
        location: "Google/Chrome",
        detect: Some("com.operasoftware.Opera"),
    },
    Browser {
        name: "Opera GX",
        location: "Google/Chrome",
        detect: Some("com.operasoftware.OperaGX"),
    },
];

#[cfg(all(unix, not(target_os = "macos")))]
const BROWSERS: &[Browser] = &[
    browser("Chrome", "google-chrome"),
    browser("Chrome Beta", "google-chrome-beta"),
    browser("Chromium", "chromium"),
    browser("Edge", "microsoft-edge"),
    browser("Brave", "BraveSoftware/Brave-Browser"),
    browser("Vivaldi", "vivaldi"),
    browser("Opera", "opera"),
];

#[cfg(windows)]
const BROWSERS: &[Browser] = &[
    browser("Chrome", r"Google\Chrome"),
    browser("Chromium", r"Chromium"),
    browser("Edge", r"Microsoft\Edge"),
    browser("Brave", r"BraveSoftware\Brave-Browser"),
    browser("Vivaldi", r"Vivaldi"),
    // Opera and Opera GX read Chrome's registration on Windows. They share a registry key,
    // so tell them apart by their profile folders in %APPDATA%.
    Browser {
        name: "Opera",
        location: r"Google\Chrome",
        detect: Some(r"%APPDATA%\Opera Software\Opera Stable"),
    },
    Browser {
        name: "Opera GX",
        location: r"Google\Chrome",
        detect: Some(r"%APPDATA%\Opera Software\Opera GX Stable"),
    },
];

/// Registers the host for every installed browser and reports which ones can reach the app.
pub(crate) fn register() -> io::Result<Connector> {
    let manifest = installed(std::env::current_exe()?)
        .map(|path| manifest(&path))
        .transpose()?;
    platform::register(manifest.as_deref())
}

/// The file that starts the app. An update on Linux replaces it while the app runs, and the
/// system then adds a suffix to the old path. None keeps the registration as it is.
fn installed(executable: PathBuf) -> Option<PathBuf> {
    if executable.is_file() {
        return Some(executable);
    }
    let path = PathBuf::from(executable.to_str()?.strip_suffix(" (deleted)")?);
    path.is_file().then_some(path)
}

fn manifest(executable: &Path) -> io::Result<String> {
    let path = executable
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "app path is not Unicode"))?;
    let mut text = serde_json::to_string_pretty(&serde_json::json!({
        "name": HOST_NAME,
        "description": "BodoDownload browser handoff",
        "path": path,
        "type": "stdio",
        "allowed_origins": crate::browser_host::ALLOWED_ORIGINS,
    }))?;
    text.push('\n');
    Ok(text)
}

/// Writes `text` to `path` unless it already holds it, replacing the file in one step.
fn write_if_changed(path: &Path, text: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(directory)?;
    let file = tempfile::NamedTempFile::new_in(directory)?;
    std::fs::write(file.path(), text)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn add(browsers: &mut Vec<&'static str>, name: &'static str) {
    if !browsers.contains(&name) {
        browsers.push(name);
    }
}

fn file_name() -> PathBuf {
    PathBuf::from(format!("{HOST_NAME}.json"))
}

#[cfg(unix)]
mod platform {
    use super::*;

    fn root() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if cfg!(target_os = "macos") {
            Some(home.join("Library/Application Support"))
        } else {
            Some(
                std::env::var_os("XDG_CONFIG_HOME")
                    .map_or_else(|| home.join(".config"), PathBuf::from),
            )
        }
    }

    pub(super) fn register(manifest: Option<&str>) -> io::Result<Connector> {
        let root = root().ok_or(io::ErrorKind::NotFound)?;
        Ok(register_in(&root, manifest))
    }

    pub(super) fn register_in(root: &Path, manifest: Option<&str>) -> Connector {
        let mut browsers = Vec::new();
        for browser in BROWSERS {
            // Only browsers that have run at least once; the next start picks up new ones.
            if !root
                .join(browser.detect.unwrap_or(browser.location))
                .exists()
            {
                continue;
            }
            let path = root
                .join(browser.location)
                .join("NativeMessagingHosts")
                .join(file_name());
            match manifest.map_or(Ok(()), |manifest| write_if_changed(&path, manifest)) {
                Ok(()) => add(&mut browsers, browser.name),
                Err(error) => eprintln!("Could not connect {}: {error}", browser.name),
            }
        }
        Connector { browsers }
    }
}

/// Registering Opera creates Chrome's key. Chrome adds more to it when it first runs.
#[cfg(any(windows, test))]
fn has_run(values: u32, mut keys: impl Iterator<Item = String>) -> bool {
    values > 0 || keys.any(|key| !key.eq_ignore_ascii_case("NativeMessagingHosts"))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    pub(super) fn register(manifest: Option<&str>) -> io::Result<Connector> {
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?);
        let path = root
            .join("BodoDownload")
            .join("NativeMessagingHosts")
            .join(file_name());
        if let Some(manifest) = manifest {
            write_if_changed(&path, manifest)?;
        }
        let path = path.to_str().ok_or(io::ErrorKind::InvalidData)?;
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let mut browsers = Vec::new();
        for browser in BROWSERS {
            // Only browsers that have run at least once; the next start picks up new ones.
            let detect = browser.detect.unwrap_or(browser.location);
            let installed = match detect.strip_prefix(r"%APPDATA%\") {
                Some(folder) => std::env::var_os("APPDATA")
                    .is_some_and(|appdata| PathBuf::from(appdata).join(folder).is_dir()),
                None => user
                    .open_subkey(format!(r"Software\{detect}"))
                    .is_ok_and(|key| {
                        let values = key.query_info().map_or(0, |info| info.values);
                        has_run(values, key.enum_keys().map_while(Result::ok))
                    }),
            };
            if !installed {
                continue;
            }
            let key = format!(
                r"Software\{}\NativeMessagingHosts\{HOST_NAME}",
                browser.location
            );
            let written = user.create_subkey(&key).and_then(|(key, _)| {
                if key
                    .get_value::<String, _>("")
                    .is_ok_and(|current| current == path)
                {
                    Ok(())
                } else {
                    key.set_value("", &path)
                }
            });
            match written {
                Ok(()) => add(&mut browsers, browser.name),
                Err(error) => eprintln!("Could not connect {}: {error}", browser.name),
            }
        }
        Ok(Connector { browsers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_names_the_host_and_only_the_extension() {
        let text = manifest(Path::new(
            "/Applications/BodoDownload.app/Contents/MacOS/bododownload",
        ))
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["name"], HOST_NAME);
        assert_eq!(value["type"], "stdio");
        assert_eq!(
            value["path"],
            "/Applications/BodoDownload.app/Contents/MacOS/bododownload"
        );
        assert_eq!(
            value["allowed_origins"],
            serde_json::json!([
                "chrome-extension://kkeibjlcjfamjfmbkabdkfihmlebfkjc/",
                "chrome-extension://gjjjikammdocmkfdbahglcnoidlbfbbb/"
            ])
        );
    }

    #[test]
    fn a_replaced_executable_keeps_its_installed_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bododownload");
        let deleted = directory.path().join("bododownload (deleted)");
        assert_eq!(installed(deleted.clone()), None);
        std::fs::write(&path, "new version").unwrap();
        assert_eq!(installed(deleted), Some(path.clone()));
        assert_eq!(installed(path.clone()), Some(path.clone()));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(installed(path), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unknown_executable_leaves_registered_browsers_alone() {
        let root = tempfile::tempdir().unwrap();
        let folder = BROWSERS
            .iter()
            .find(|browser| browser.name == "Vivaldi")
            .unwrap()
            .location;
        let host = root
            .path()
            .join(folder)
            .join("NativeMessagingHosts")
            .join(file_name());
        write_if_changed(&host, "installed").unwrap();
        let connected = platform::register_in(root.path(), None);
        assert_eq!(connected.browsers, ["Vivaldi"]);
        assert_eq!(std::fs::read_to_string(&host).unwrap(), "installed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn registering_opera_does_not_report_chrome() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("com.operasoftware.Opera")).unwrap();
        for _ in 0..2 {
            let connected = platform::register_in(root.path(), Some("host"));
            assert_eq!(connected.browsers, ["Opera"]);
        }
        let chrome = root.path().join("Google/Chrome");
        assert!(chrome
            .join("NativeMessagingHosts")
            .join(file_name())
            .is_file());
        std::fs::write(chrome.join("Local State"), "{}").unwrap();
        let connected = platform::register_in(root.path(), Some("host"));
        assert_eq!(connected.browsers, ["Chrome", "Opera"]);
    }

    #[test]
    fn a_registry_key_with_only_our_host_is_not_an_installed_browser() {
        let ours = || ["NativeMessagingHosts".to_owned()].into_iter();
        assert!(!has_run(0, std::iter::empty()));
        assert!(!has_run(0, ours()));
        assert!(has_run(0, ours().chain(["BLBeacon".to_owned()])));
        assert!(has_run(1, ours()));
    }

    #[test]
    fn rewriting_the_same_manifest_leaves_the_file_alone() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("NativeMessagingHosts")
            .join(file_name());
        write_if_changed(&path, "one").unwrap();
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_if_changed(&path, "one").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), first);
        write_if_changed(&path, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
    }
}
