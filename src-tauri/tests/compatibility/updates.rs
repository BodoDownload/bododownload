//! Only Rust chooses the release, URL and installer. The webview can accept a
//! particular offer, but cannot supply an endpoint, an executable or a key.
use bododownload_update_policy::{
    asset, release_feed, target, Action, Offer, Result, Target, KEY, STORE,
};
use reqwest::Client;
use std::time::Duration;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

#[cfg(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store")))]
#[path = "../../../crates/slint-app/src/updates/app_store.rs"]
mod app_store;
#[cfg(desktop_updater)]
#[path = "../../src/installer/desktop.rs"]
mod desktop;
#[cfg(desktop_updater)]
use bododownload_update_policy::{fetch, persist, Artifact, Feed, PACKAGE_LIMIT};

#[cfg(desktop_updater)]
async fn stage(
    app: &AppHandle,
    client: &Client,
    feed: Feed,
    artifact: &Artifact,
    target: Target,
) -> Result<bool> {
    let update = desktop::restored(app, &feed, target, artifact)?;
    let directory = desktop::cache(app)?;
    if std::fs::read_to_string(directory.join("attempted"))
        .is_ok_and(|version| version == update.version)
    {
        return Ok(false);
    }
    let package = fetch(client, &artifact.url, PACKAGE_LIMIT, 180).await?;
    tauri::async_runtime::spawn_blocking(move || {
        update.verify(&package)?;
        persist(&directory, &feed, &package)
    })
    .await??;
    Ok(true)
}

#[derive(Clone, Copy, PartialEq)]
enum Surface {
    WebView,
    Native,
}

trait OfferSurface {
    fn surface(&self, native_live: bool) -> Surface;
    fn matches(&self, version: &str, surface: Surface, native_live: bool) -> bool;
}
impl OfferSurface for Offer {
    fn surface(&self, native_live: bool) -> Surface {
        if native_live && !self.required {
            Surface::Native
        } else {
            Surface::WebView
        }
    }

    fn matches(&self, version: &str, surface: Surface, native_live: bool) -> bool {
        self.version.to_string() == version && self.surface(native_live) == surface
    }
}

fn native_live(_app: &AppHandle) -> bool {
    #[cfg(windows)]
    return crate::desktop::native_queue::live(_app);
    #[cfg(not(windows))]
    false
}

// Use this for cached and staged offers too. Opening Settings must never
// duplicate an optional prompt that already belongs to the queue.
fn webview_offer(app: &AppHandle, current: Option<&Offer>) -> Option<Offer> {
    current
        .filter(|offer| offer.surface(native_live(app)) == Surface::WebView)
        .cloned()
}

#[derive(Default)]
pub(crate) struct Updates {
    current: Mutex<Option<Offer>>,
    #[cfg(desktop_updater)]
    manual_only: bool,
}

pub(crate) fn setup(app: &AppHandle) {
    use tauri::Manager;
    #[cfg(desktop_updater)]
    let manual_only = desktop::install_pending(app).is_err();
    app.manage(Updates {
        current: Mutex::default(),
        #[cfg(desktop_updater)]
        manual_only,
    });
}

async fn store_url(_app: &AppHandle) -> Result<Option<&'static str>> {
    if let Some(url) = STORE.filter(|url| !url.is_empty()) {
        if !url.starts_with("https://") {
            return Err("Invalid store URL".into());
        }
        return Ok(Some(url));
    }
    #[cfg(target_os = "android")]
    if crate::android::installed_from_play(_app).await? {
        return Ok(Some(
            "https://play.google.com/store/apps/details?id=com.bododownload.client",
        ));
    }
    Ok(None)
}

async fn check(
    app: &AppHandle,
    _state: &Updates,
    target: Target,
    key: Option<&str>,
) -> Result<Option<Offer>> {
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .build()?;
    let current = &app.package_info().version;
    #[cfg(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store")))]
    if matches!(target.key, "darwin-aarch64" | "ios-aarch64") {
        return app_store::check(&client, current, key).await;
    }
    let (_feed, release) = release_feed(&client, key).await?;
    let Some(artifact) = release.available(current, target) else {
        return Ok(None);
    };
    let mut offer = Offer {
        version: release.version.clone(),
        required: release.required(current, key.is_some()),
        action: Action::Download,
        url: if target.key == "darwin-aarch64" {
            asset(&release.version, "macos-arm64.dmg")
        } else {
            artifact.url.clone()
        },
    };
    if let Some(url) = store_url(app).await? {
        offer.action = Action::Store;
        offer.url = url.into();
    } else {
        #[cfg(desktop_updater)]
        if !_state.manual_only
            && key.is_some()
            && !artifact.signature.is_empty()
            && desktop::supported()
        {
            if stage(app, &client, _feed, artifact, target).await? {
                offer.action = Action::Restart;
            }
        }
    }
    Ok(Some(offer))
}

#[tauri::command]
pub(crate) async fn check_for_update(
    app: AppHandle,
    state: State<'_, Updates>,
) -> std::result::Result<Option<Offer>, ()> {
    // Native development and previews should never touch the installed app's cache.
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let Some(target) = target(std::env::consts::OS, std::env::consts::ARCH) else {
        return Ok(None);
    };
    // Native startup and the first WebView can ask concurrently. Let the
    // prompt see the verified offer instead of losing the race to the checker.
    #[cfg(windows)]
    let mut current = state.current.lock().await;
    #[cfg(windows)]
    if crate::desktop::native_queue::recently_checked(&app) {
        return Ok(webview_offer(&app, current.as_ref()));
    }
    #[cfg(not(windows))]
    let mut current = state.current.try_lock().map_err(|_| ())?;
    if current
        .as_ref()
        .is_some_and(|offer| offer.action == Action::Restart)
    {
        return Ok(webview_offer(&app, current.as_ref()));
    }
    *current = check(&app, &state, target, KEY.filter(|s| !s.is_empty()))
        .await
        .map_err(|error| {
            eprintln!("Update check unavailable: {error}");
        })?;
    #[cfg(windows)]
    {
        let offer = current.as_ref();
        crate::desktop::native_queue::checked(
            &app,
            offer.map(|item| item.version.to_string()),
            offer.is_some_and(|item| item.action == Action::Restart),
            offer.is_some_and(|item| item.required),
        );
    }
    Ok(webview_offer(&app, current.as_ref()))
}

#[tauri::command]
pub(crate) async fn accept_update(
    app: AppHandle,
    state: State<'_, Updates>,
    version: String,
) -> std::result::Result<(), String> {
    accept(&app, &state, &version, Surface::WebView)
}

#[cfg(windows)]
pub(crate) fn accept_native_update(
    app: &AppHandle,
    state: &Updates,
    version: &str,
) -> std::result::Result<(), String> {
    accept(app, state, version, Surface::Native)
}

fn accept(
    app: &AppHandle,
    state: &Updates,
    version: &str,
    surface: Surface,
) -> std::result::Result<(), String> {
    // A queued click may now refer to a different release, or to a release
    // promoted to mandatory. Check both under the same lock as acceptance.
    let current = state
        .current
        .try_lock()
        .map_err(|_| "Checking for updates. Try again in a moment.")?;
    let offer = current
        .as_ref()
        .filter(|item| item.matches(version, surface, native_live(app)))
        .ok_or("This update has changed. Reopen the app to check again.")?;
    apply(app, offer)?;
    #[cfg(windows)]
    if surface == Surface::Native {
        // Consume only after success, while a newer check cannot replace it.
        let mut current = current;
        *current = None;
        crate::desktop::native_queue::checked(app, None, false, false);
    }
    Ok(())
}

fn apply(app: &AppHandle, offer: &Offer) -> std::result::Result<(), String> {
    #[cfg(desktop_updater)]
    if offer.action == Action::Restart {
        use tauri::Manager;
        let engine = app.state::<bododownload_engine::Engine>();
        if engine.has_transfer_work() || engine.has_running_transfers() {
            return Err(
                "Wait for your downloads to finish or pause them before restarting.".into(),
            );
        }
        app.request_restart();
        return Ok(());
    }
    app.opener()
        .open_url(&offer.url, None::<&str>)
        .map_err(|_| "Couldn’t open the update. Please try again.".into())
}

#[cfg(test)]
mod tests;
