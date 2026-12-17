use std::{collections::HashMap, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use minisign_verify::{PublicKey, Signature};
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};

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
