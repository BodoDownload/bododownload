//! Only Rust chooses the release, URL and installer. The webview can accept a
//! particular offer, but cannot supply an endpoint, an executable or a key.
use std::{collections::HashMap, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use minisign_verify::{PublicKey, Signature};
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

#[cfg(desktop_updater)]
mod desktop;
#[cfg(any(target_os = "ios", all(target_os = "macos", feature = "mac-app-store")))]
mod app_store;

const RELEASES: &str = "https://github.com/BodoDownload/bododownload/releases";
const FEED: &str =
    "https://github.com/BodoDownload/bododownload/releases/latest/download/latest.json";
const KEY: Option<&str> = option_env!("TAURI_UPDATER_PUBLIC_KEY");
const STORE: Option<&str> = option_env!("BODODOWNLOAD_STORE_URL");
const FEED_LIMIT: usize = 64 * 1024;
const SIGNATURE_LIMIT: usize = 2048;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    version: Version,
    minimum_version: Option<Version>,
    platforms: HashMap<String, Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    url: String,
    #[cfg(desktop_updater)]
    #[serde(default)]
    signature: String,
}

#[derive(Serialize, Deserialize)]
struct Feed {
    body: String,
    signature: String,
}

impl Feed {
    fn parse(&self, key: Option<&str>) -> Result<Release> {
        if let Some(key) = key {
            let public = PublicKey::decode(&String::from_utf8(STANDARD.decode(key.trim())?)?)?;
            let signature =
                Signature::decode(&String::from_utf8(STANDARD.decode(self.signature.trim())?)?)?;
            public.verify(self.body.as_bytes(), &signature, false)?;
        }
        Ok(serde_json::from_str(&self.body)?)
    }
}

#[derive(Clone, Copy)]
struct Target {
    key: &'static str,
    package: &'static str,
}

fn target(os: &str, arch: &str) -> Option<Target> {
    let (key, package) = match (os, arch) {
        ("windows", "x86_64") => ("windows-x86_64", "windows-x64-setup.exe"),
        ("macos", "aarch64") => ("darwin-aarch64", "macos-arm64.app.tar.gz"),
        ("ios", "aarch64") => ("ios-aarch64", ""),
        ("android", "aarch64") => ("android-aarch64", "android-arm64.apk"),
        ("linux", "aarch64") => ("linux-aarch64", "linux-arm64.deb"),
        _ => return None,
    };
    Some(Target { key, package })
}

fn asset(version: &Version, package: &str) -> String {
    format!("{RELEASES}/download/v{version}/bododownload-v{version}-{package}")
}

impl Release {
    // Never offer an unsupported target, a prerelease, a repack of the same
    // version or a version that could not itself meet the signed policy.
    fn available(&self, current: &Version, target: Target) -> Option<&Artifact> {
        if !self.version.pre.is_empty()
            || !self.version.build.is_empty()
            || self.version.cmp_precedence(current).is_le()
            || self
                .minimum_version
                .as_ref()
                .is_some_and(|minimum| minimum > &self.version)
        {
            return None;
        }
        self.platforms
            .get(target.key)
            .filter(|item| item.url == asset(&self.version, target.package))
    }

    fn required(&self, current: &Version, authenticated: bool) -> bool {
        authenticated
            && self
                .minimum_version
                .as_ref()
                .is_some_and(|min| min.cmp_precedence(current).is_gt())
    }
}

async fn fetch(client: &Client, url: &str, limit: usize, seconds: u64) -> Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(seconds))
        .send()
        .await?
        .error_for_status()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > limit as u64)
    {
        return Err("Invalid update response".into());
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - data.len() {
            return Err("Update response exceeds the size limit".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Download,
    Store,
    Restart,
}

#[derive(Clone, Serialize)]
pub(crate) struct Offer {
    version: Version,
    required: bool,
    action: Action,
    #[serde(skip)]
    url: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Surface {
    WebView,
    Native,
}

impl Offer {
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
            "https://play.google.com/store/apps/details?id=com.bybodo.bododownload",
        ));
    }
    Ok(None)
}

async fn release_feed(client: &Client, key: Option<&str>) -> Result<(Feed, Release)> {
    let body = String::from_utf8(fetch(client, FEED, FEED_LIMIT, 10).await?)?;
    let signature = if key.is_some() {
        String::from_utf8(fetch(client, &format!("{FEED}.sig"), SIGNATURE_LIMIT, 10).await?)?
    } else {
        String::new()
    };
    let feed = Feed { body, signature };
    let release = feed.parse(key)?;
    Ok((feed, release))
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
            if desktop::stage(app, &client, _feed, artifact, target).await? {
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
