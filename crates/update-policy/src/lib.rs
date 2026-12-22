//! Release selection, signed feed validation and the one-shot installer handoff.
//! Both the installed app and the desktop installer use these definitions.
mod pending;
#[cfg(all(feature = "desktop-updater", any(windows, target_os = "macos")))]
pub use pending::is_pending;
#[cfg(windows)]
pub use pending::unpack_setup_in;
pub use pending::{clean_leftovers, persist, take_pending, PACKAGE_LIMIT};

use std::{collections::HashMap, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use minisign_verify::{PublicKey, Signature};
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};

const RELEASES: &str = "https://github.com/BodoDownload/bododownload/releases";
pub const FEED: &str =
    "https://github.com/BodoDownload/bododownload/releases/latest/download/latest.json";
pub const KEY: Option<&str> = option_env!("TAURI_UPDATER_PUBLIC_KEY");
pub const STORE: Option<&str> = option_env!("BODODOWNLOAD_STORE_URL");
pub const FEED_LIMIT: usize = 64 * 1024;
const SIGNATURE_LIMIT: usize = 2048;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: Version,
    pub minimum_version: Option<Version>,
    pub platforms: HashMap<String, Artifact>,
}

#[derive(Deserialize)]
pub struct Artifact {
    pub url: String,
    #[cfg(all(feature = "desktop-updater", any(windows, target_os = "macos")))]
    #[serde(default)]
    pub signature: String,
}

#[derive(Serialize, Deserialize)]
pub struct Feed {
    pub body: String,
    pub signature: String,
}

impl Feed {
    pub fn parse(&self, key: Option<&str>) -> Result<Release> {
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
pub struct Target {
    pub key: &'static str,
    package: &'static str,
}

pub fn target(os: &str, arch: &str) -> Option<Target> {
    let (key, package) = match (os, arch) {
        ("windows", "x86_64") => ("windows-x86_64", "windows-x64-setup.exe"),
        ("macos", "aarch64") => ("darwin-aarch64", "macos-arm64.app.tar.gz"),
        ("ios", "aarch64") => ("ios-aarch64", ""),
        ("android", "aarch64") => ("android-aarch64", "android-arm64.apk"),
        ("linux", "aarch64") => ("linux-aarch64", "linux-arm64.deb"),
        ("linux", "x86_64") => ("linux-x86_64", "linux-x64.deb"),
        _ => return None,
    };
    Some(Target { key, package })
}

pub fn asset(version: &Version, package: &str) -> String {
    format!("{RELEASES}/download/v{version}/bododownload-v{version}-{package}")
}

impl Release {
    // Never offer an unsupported target, a prerelease, a repack of the same
    // version or a version that could not itself meet the signed policy.
    pub fn available(&self, current: &Version, target: Target) -> Option<&Artifact> {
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

    pub fn required(&self, current: &Version, authenticated: bool) -> bool {
        authenticated
            && self
                .minimum_version
                .as_ref()
                .is_some_and(|min| min.cmp_precedence(current).is_gt())
    }
}

pub async fn fetch(client: &Client, url: &str, limit: usize, seconds: u64) -> Result<Vec<u8>> {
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
pub enum Action {
    Download,
    Store,
    Restart,
}

#[derive(Clone, Serialize)]
pub struct Offer {
    pub version: Version,
    pub required: bool,
    pub action: Action,
    #[serde(skip)]
    pub url: String,
}

pub async fn release_feed(client: &Client, key: Option<&str>) -> Result<(Feed, Release)> {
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

#[cfg(test)]
mod tests;
