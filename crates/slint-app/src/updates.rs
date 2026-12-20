//! Use the same pinned release feed and App Store policy as the installer.
use crate::{App, Session};
use slint::ComponentHandle;
include!("../../../src-tauri/src/updates/policy.rs");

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
#[path = "../../../src-tauri/src/updates/app_store.rs"]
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
    use std::{fs, io::Write, path::Path};
    use tempfile::NamedTempFile;
    include!("../../../src-tauri/src/updates/persist.rs");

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
        let package = fetch(client, &artifact.url, 128 * 1024 * 1024, 180).await?;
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

pub fn connect(app: &App, engine: bododownload_engine::Engine, _state: &std::path::Path) {
    if crate::platform::tester_build() {
        #[cfg(dev_updater)]
        dev::connect(app, engine, _state.to_owned());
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
    tokio::spawn(async move {
        let mut previous = None;
        loop {
            match check(store.clone(), can_install).await {
                Ok(Some(offer)) => {
                    let restart = offer.action == Action::Restart;
                    let fingerprint = (offer.version.clone(), offer.required);
                    if previous.as_ref() != Some(&fingerprint) {
                        previous = Some(fingerprint);
                        let engine = engine.clone();
                        if weak
                            .upgrade_in_event_loop(move |app| {
                                let s = app.global::<Session>();
                                s.set_release_version(offer.version.to_string().into());
                                s.set_release_required(offer.required);
                                s.set_release_action(
                                    match offer.action {
                                        Action::Restart => "Restart now",
                                        Action::Store => "Open store",
                                        Action::Download => "Download update",
                                    }
                                    .into(),
                                );
                                let ui = app.as_weak();
                                s.on_accept_release(move || {
                                    let Some(app) = ui.upgrade() else { return };
                                    let s = app.global::<Session>();
                                    if restart {
                                        if engine.has_running_transfers()
                                            || s.get_busy()
                                            || s.get_accepting()
                                        {
                                            return;
                                        }
                                        #[cfg(desktop_updater)]
                                        if std::env::current_exe().is_ok() {
                                            crate::RESTART.set(true);
                                            s.invoke_request_quit();
                                        }
                                    } else if open(&offer.url).is_err() {
                                        s.set_release_error(
                                            "Couldn’t open the update. Please try again.".into(),
                                        );
                                    } else if !offer.required {
                                        s.set_release_version("".into());
                                    }
                                });
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    if restart {
                        break;
                    }
                }
                Ok(None) => (),
                Err(error) => eprintln!("Update check unavailable: {error}"),
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}
