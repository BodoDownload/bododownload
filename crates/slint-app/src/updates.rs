//! Use the same pinned release feed and App Store policy as the installer.
use crate::{App, Session};
use bododownload_engine::Engine;
use bododownload_update_policy::{asset, release_feed, target, Action, Offer, Result, KEY, STORE};
use reqwest::Client;
use semver::Version;
use slint::ComponentHandle;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

#[cfg(all(
    any(dev_updater, test),
    not(any(target_os = "ios", target_os = "android"))
))]
mod desktop_dev;
#[cfg(any(dev_updater, test))]
pub(crate) mod dev;
#[cfg(any(dev_updater, test))]
mod dev_feed;
#[cfg(all(any(dev_updater, test), not(target_os = "ios")))]
mod dev_package;

#[cfg(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store")))]
mod app_store;

#[cfg(desktop_updater)]
pub fn update_directory() -> Option<std::path::PathBuf> {
    if crate::platform::tester_build() {
        return None;
    }
    Some(dirs::cache_dir()?.join(env!("BODO_APP_ID")).join("updates"))
}

#[cfg(desktop_updater)]
mod staging {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use bododownload_update_policy::{fetch, persist, Artifact, Feed, PACKAGE_LIMIT};
    use minisign_verify::{PublicKey, Signature};
    use std::fs;

    pub async fn stage(
        client: &Client,
        feed: Feed,
        artifact: &Artifact,
        version: &Version,
        key: &str,
    ) -> Result<bool> {
        let dir = update_directory().ok_or("Missing cache")?;
        if artifact.signature.is_empty()
            || fs::read_to_string(dir.join("attempted")).is_ok_and(|v| v == version.to_string())
        {
            return Ok(false);
        }
        let public = PublicKey::decode(&String::from_utf8(STANDARD.decode(key.trim())?)?)?;
        let signature = Signature::decode(&String::from_utf8(
            STANDARD.decode(artifact.signature.trim())?,
        )?)?;
        let package = fetch(client, &artifact.url, PACKAGE_LIMIT, 180).await?;
        let expected = version.clone();
        tokio::task::spawn_blocking(move || -> Result<bool> {
            public.verify(&package, &signature, false)?;
            let signed = signature
                .trusted_comment()
                .split('\t')
                .find_map(|s| s.strip_prefix("version:"))
                .ok_or("Missing signed version")?;
            if Version::parse(signed.trim_start_matches('v'))? != expected {
                return Err("Wrong signed version".into());
            }
            persist(&dir, &feed, &package)?;
            Ok(true)
        })
        .await?
    }
}

async fn check(store: Option<String>, _can_install: bool) -> Result<Option<Offer>> {
    let current = Version::parse(env!("BODO_APP_VERSION"))?;
    let key = KEY.filter(|s| !s.is_empty());
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .build()?;
    #[cfg(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store")))]
    if cfg!(any(target_os = "ios", feature = "mac-app-store")) {
        return app_store::check(&client, &current, key).await;
    }
    let Some(target) = target(std::env::consts::OS, std::env::consts::ARCH) else {
        return Ok(None);
    };
    let (_feed, release) = release_feed(&client, key).await?;
    let Some(artifact) = release.available(&current, target) else {
        return Ok(None);
    };
    let mut offer = Offer {
        required: release.required(&current, key.is_some()),
        version: release.version.clone(),
        url: if target.key == "darwin-aarch64" {
            asset(&release.version, "macos-arm64.dmg")
        } else {
            artifact.url.clone()
        },
        action: Action::Download,
    };
    if let Some(url) = store {
        if !url.starts_with("https://") {
            return Err("Invalid store URL".into());
        }
        offer.action = Action::Store;
        offer.url = url;
    } else {
        #[cfg(desktop_updater)]
        if let Some(key) = key.filter(|_| _can_install) {
            if staging::stage(&client, _feed, artifact, &release.version, key)
                .await
                .unwrap_or(false)
            {
                offer.action = Action::Restart;
            }
        }
    }
    Ok(Some(offer))
}

fn open(url: &str) -> Result<()> {
    if !url.starts_with("https://") {
        return Err("Invalid update link".into());
    }
    #[cfg(target_os = "android")]
    crate::android::dispatch("update", url);
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn bodo_open_update(url: *const std::ffi::c_char);
        }
        let value = std::ffi::CString::new(url)?;
        unsafe { bodo_open_update(value.as_ptr()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    webbrowser::open(url)?;
    Ok(())
}

pub fn connect(app: &App, engine: Engine, _state: &std::path::Path) {
    if crate::platform::tester_build() {
        #[cfg(dev_updater)]
        dev::connect(app, engine, _state.to_owned());
        return;
    }
    #[cfg(not(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store"))))]
    if target(std::env::consts::OS, std::env::consts::ARCH).is_none() {
        return;
    }
    let store = STORE.filter(|s| !s.is_empty()).map(str::to_owned);
    #[cfg(target_os = "android")]
    let store = store.or_else(|| {
        crate::android::installed_from_play().then(|| {
            format!(
                "https://play.google.com/store/apps/details?id={}",
                env!("BODO_APP_ID")
            )
        })
    });
    let weak = app.as_weak();
    let can_install = crate::CAN_INSTALL.get();
    let manual = Arc::new(Notify::new());
    checking(app);
    // One worker serializes automatic and explicit checks. A manual request
    // wakes the existing timer instead of racing a second staging operation.
    tokio::spawn(async move {
        loop {
            let result = check(store.clone(), can_install).await;
            let staged = matches!(&result, Ok(Some(offer)) if offer.action == Action::Restart);
            let engine = engine.clone();
            let request = manual.clone();
            if weak
                .upgrade_in_event_loop(move |app| checked(&app, engine, result, request))
                .is_err()
                || staged
            {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_secs(6 * 3600), manual.notified()).await;
            if weak.upgrade_in_event_loop(|app| checking(&app)).is_err() {
                break;
            }
        }
    });
}

fn checking(app: &App) {
    let s = app.global::<Session>();
    s.set_update_title("Check for updates".into());
    s.set_update_locked(true);
    s.set_update_status("Checking…".into());
}

fn checked(app: &App, engine: Engine, result: Result<Option<Offer>>, manual: Arc<Notify>) {
    let s = app.global::<Session>();
    let mut link = None;
    let mut staged = false;
    let status = match result {
        Ok(Some(offer)) => {
            staged = offer.action == Action::Restart;
            if !staged {
                link = Some(offer.url.clone());
            }
            let status = match offer.action {
                Action::Restart => "Ready on launch",
                Action::Store => "Open store",
                Action::Download => "Download update",
            };
            // Only an authenticated minimum version may interrupt the user.
            // An optional update lives solely in Settings, even when staged.
            if offer.required {
                required_prompt(app, engine, offer);
            }
            status
        }
        Ok(None) => "Up to date",
        Err(error) => {
            eprintln!("Update check unavailable: {error}");
            "Try again"
        }
    };
    s.set_update_status(status.into());
    s.set_update_locked(staged);
    let weak = app.as_weak();
    s.on_check_updates(move || {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if s.get_update_locked() {
            return;
        }
        if let Some(url) = &link {
            s.set_update_status(
                if open(url).is_ok() {
                    status
                } else {
                    "Try again"
                }
                .into(),
            );
        } else {
            checking(&app);
            manual.notify_one();
        }
    });
}

fn required_prompt(app: &App, engine: Engine, offer: Offer) {
    let s = app.global::<Session>();
    s.set_release_required(true);
    s.set_release_error("".into());
    s.set_release_action(
        match offer.action {
            Action::Restart => "Restart now",
            Action::Store => "Open store",
            Action::Download => "Download update",
        }
        .into(),
    );
    s.set_release_version(offer.version.to_string().into());
    let weak = app.as_weak();
    s.on_accept_release(move || {
        let Some(app) = weak.upgrade() else { return };
        let s = app.global::<Session>();
        if offer.action == Action::Restart {
            if engine.has_running_transfers() || s.get_busy() || s.get_accepting() {
                return;
            }
            #[cfg(desktop_updater)]
            if std::env::current_exe().is_ok() {
                crate::RESTART.set(true);
                s.invoke_request_quit();
            }
        } else if open(&offer.url).is_err() {
            s.set_release_error("Couldn’t open the update. Please try again.".into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(action: Action, required: bool) -> Result<Option<Offer>> {
        Ok(Some(Offer {
            version: Version::new(2, 0, 0),
            required,
            action,
            url: "https://example.invalid/update".into(),
        }))
    }

    #[test]
    fn optional_updates_stay_in_settings_and_required_updates_still_block() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("queue")).unwrap();
        let app = App::new().unwrap();
        let s = app.global::<Session>();
        let manual = Arc::new(Notify::new());
        let show = |result| checked(&app, engine.clone(), result, manual.clone());
        show(Err("offline".into()));
        assert_eq!(s.get_update_status(), "Try again");
        s.invoke_check_updates();
        assert!(s.get_update_locked());
        show(Ok(None));
        assert_eq!(s.get_update_status(), "Up to date");
        assert!(!s.get_update_locked());
        for (action, label) in [
            (Action::Store, "Open store"),
            (Action::Download, "Download update"),
            (Action::Restart, "Ready on launch"),
        ] {
            show(offer(action, false));
            assert_eq!(s.get_update_status(), label);
            assert_eq!(s.get_update_locked(), action == Action::Restart);
            assert_eq!(s.get_release_version(), "");
            assert!(!s.get_release_modal());
        }
        show(offer(Action::Restart, true));
        assert!(s.get_release_modal());
        assert_eq!(s.get_release_action(), "Restart now");
        assert!(s.get_release_required());
        assert_eq!(s.get_release_version(), "2.0.0");
    }
}
