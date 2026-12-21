//! Cross-check the signed Dev manifest with the GitHub Actions API.
//! No GitHub credentials, stable keys, tags or release feeds are used here.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use bododownload_update_policy::{fetch, Result};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read},
    time::Duration,
};

const REPO: u64 = 1494130157;
const API: &str = "https://api.github.com/repos/BodoDownload/bododownload/actions";
const RUNS: &str =
    "workflows/package.yml/runs?branch=development&event=push&status=success&per_page=5";
const LIMIT: usize = 256 * 1024;
pub(super) const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) struct Package {
    name: &'static str,
    // iOS links to the build instead of extracting an installer.
    #[cfg(any(not(target_os = "ios"), test))]
    pub(super) suffix: &'static str,
}

pub(super) fn target(os: &str, arch: &str) -> Option<Package> {
    let artifact = match (os, arch) {
        ("windows", "x86_64") => ("windows-x64", ".exe"),
        ("macos", "aarch64") => ("macos-arm64", ".dmg"),
        ("linux", "aarch64") => ("linux-arm64", ".deb"),
        ("linux", "x86_64") => ("linux-x64", ".deb"),
        ("android", "aarch64") => ("android-arm64", ".apk"),
        ("ios", "aarch64") => ("ios-simulator-arm64", ".zip"),
        _ => return None,
    };
    Some(Package {
        name: artifact.0,
        #[cfg(any(not(target_os = "ios"), test))]
        suffix: artifact.1,
    })
}

#[derive(Deserialize)]
struct Repository {
    id: u64,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    run_number: u64,
    head_sha: String,
    head_branch: String,
    status: String,
    conclusion: Option<String>,
    event: String,
    path: String,
    repository: Repository,
    head_repository: Repository,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

impl Runs {
    fn newer(self, current: u64) -> Option<Run> {
        self.workflow_runs
            .into_iter()
            .filter(|r| {
                r.repository.id == REPO
                    && r.head_repository.id == REPO
                    && r.path == ".github/workflows/package.yml"
                    && r.head_branch == "development"
                    && r.event == "push"
                    && r.status == "completed"
                    && r.conclusion.as_deref() == Some("success")
                    && r.id > 0
                    && current > 0
                    && r.run_number > current
                    && r.head_sha.len() == 40
                    && r.head_sha.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .max_by_key(|r| r.run_number)
    }
}

#[derive(Deserialize)]
struct Origin {
    id: u64,
    repository_id: u64,
    head_repository_id: u64,
    head_branch: String,
    head_sha: String,
}

#[derive(Deserialize)]
struct Artifact {
    id: u64,
    name: String,
    size_in_bytes: u64,
    expired: bool,
    digest: Option<String>,
    workflow_run: Origin,
}

#[derive(Deserialize)]
struct Artifacts {
    artifacts: Vec<Artifact>,
}

#[derive(Clone, Debug)]
pub(super) struct Update {
    pub(super) build: u64,
    pub(super) package: Package,
    pub(super) id: u64,
    pub(super) run: u64,
    pub(super) bytes: u64,
    pub(super) digest: String,
}

impl Artifacts {
    fn select(&self, run: &Run, package: Package) -> Result<Option<Update>> {
        let name = format!("bododownload-{}", package.name);
        let mut matches = self.artifacts.iter().filter(|a| a.name == name);
        let Some(item) = matches.next() else {
            return Ok(None);
        };
        let origin = &item.workflow_run;
        if matches.next().is_some()
            || item.id == 0
            || origin.id != run.id
            || origin.repository_id != REPO
            || origin.head_repository_id != REPO
            || origin.head_sha != run.head_sha
            || origin.head_branch != run.head_branch
            || !(1..=MAX_BYTES).contains(&item.size_in_bytes)
        {
            return Err("Unexpected development artifact".into());
        }
        if item.expired {
            return Ok(None);
        }
        let digest = item
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("Missing development checksum")?
            .to_ascii_lowercase();
        Ok(Some(Update {
            build: run.run_number,
            package,
            id: item.id,
            run: run.id,
            bytes: item.size_in_bytes,
            digest,
        }))
    }
}

// SPKI for the independent Dev signing key. Only the final job of a
// successful development build signs a manifest, never a PR build.
const PIN: &[u8; 44] = include_bytes!("dev-public.der");
const MANIFEST: Package = Package {
    name: "dev-manifest",
    #[cfg(any(not(target_os = "ios"), test))]
    suffix: ".json",
};
const MANIFEST_LIMIT: usize = 32 * 1024;

#[derive(Deserialize)]
struct Envelope {
    manifest: String,
    signature: String,
}

#[derive(Deserialize)]
struct SignedBuild {
    repository: String,
    branch: String,
    build: u64,
    run: u64,
    commit: String,
    artifacts: Vec<SignedFile>,
}

#[derive(Deserialize)]
struct SignedFile {
    name: String,
    id: u64,
    size: u64,
    sha256: String,
}

fn verify(bytes: &[u8], key: &[u8], run: &Run, update: &Update) -> Result<()> {
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    let message = STANDARD.decode(envelope.manifest)?;
    let signature = STANDARD.decode(envelope.signature)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&message, &signature)
        .map_err(|_| "Invalid Dev manifest signature")?;
    let signed: SignedBuild = serde_json::from_slice(&message)?;
    let name = format!("bododownload-{}", update.package.name);
    let mut files = signed.artifacts.iter().filter(|f| f.name == name);
    let file = files.next().ok_or("Unsigned Dev package")?;
    if files.next().is_some()
        || signed.repository != "BodoDownload/bododownload"
        || signed.branch != run.head_branch
        || signed.build != update.build
        || signed.run != update.run
        || signed.commit != run.head_sha
        || file.id != update.id
        || file.size != update.bytes
        || file.sha256 != update.digest
    {
        return Err("Dev manifest does not match this build".into());
    }
    Ok(())
}

// The mirror only transports bytes. Never accept its filename, digest
// or permission to follow a redirect to an arbitrary host.
pub(super) async fn mirror(update: &Update) -> Result<reqwest::Response> {
    let client = Client::builder()
        .https_only(true)
        .user_agent("BodoDownload-Dev")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or_default();
            if attempt.previous().len() < 5
                && attempt.url().scheme() == "https"
                && (host.ends_with(".blob.core.windows.net")
                    || host.ends_with(".githubusercontent.com")
                    || host == "github.com")
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let url = format!(
        "https://nightly.link/BodoDownload/bododownload/actions/artifacts/{}.zip",
        update.id
    );
    let response = client
        .get(url)
        .timeout(Duration::from_secs(180))
        .send()
        .await?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|length| length != update.bytes)
    {
        return Err("Dev update unavailable".into());
    }
    Ok(response)
}

async fn read_manifest(item: &Update) -> Result<Vec<u8>> {
    if item.bytes > MANIFEST_LIMIT as u64 {
        return Err("Oversized Dev manifest".into());
    }
    let mut response = mirror(item).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > item.bytes as usize - bytes.len() {
            return Err("Oversized Dev manifest".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() as u64 != item.bytes || format!("{:x}", Sha256::digest(&bytes)) != item.digest {
        return Err("Wrong Dev manifest".into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    if zip.len() != 1 {
        return Err("Unexpected Dev manifest archive".into());
    }
    let entry = zip.by_index(0)?;
    if !entry.is_file()
        || entry.is_symlink()
        || entry.encrypted()
        || entry.name()? != "dev-update.json"
    {
        return Err("Unexpected Dev manifest entry".into());
    }
    let mut data = Vec::new();
    entry
        .take(MANIFEST_LIMIT as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MANIFEST_LIMIT {
        return Err("Oversized Dev manifest".into());
    }
    Ok(data)
}

pub(super) async fn check(current: u64, package: Package) -> Result<Option<Update>> {
    let client = Client::builder()
        .user_agent("BodoDownload-Dev")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()?;
    let list: Runs =
        serde_json::from_slice(&fetch(&client, &format!("{API}/{RUNS}"), LIMIT, 15).await?)?;
    let Some(run) = list.newer(current) else {
        return Ok(None);
    };
    let url = format!("{API}/runs/{}/artifacts", run.id);
    let artifacts: Artifacts = serde_json::from_slice(&fetch(&client, &url, LIMIT, 15).await?)?;
    let Some(update) = artifacts.select(&run, package)? else {
        return Ok(None);
    };
    let manifest = artifacts
        .select(&run, MANIFEST)?
        .ok_or("Missing Dev manifest")?;
    verify(&read_manifest(&manifest).await?, &PIN[12..], &run, &update)?;
    Ok(Some(update))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn run() -> Value {
        json!({"id":732,"run_number":107,"head_sha":"a".repeat(40),
            "head_branch":"development","status":"completed","event":"push",
            "conclusion":"success","path":".github/workflows/package.yml",
            "repository":{"id": REPO},"head_repository":{"id": REPO}})
    }

    fn artifact() -> Value {
        json!({"id":812,"name":"bododownload-windows-x64","size_in_bytes":512,
            "expired":false,"digest":format!("sha256:{}","0".repeat(64)),
            "workflow_run":{"id":732,"repository_id":REPO,"head_repository_id":REPO,
                "head_branch":"development","head_sha":"a".repeat(40)}})
    }

    fn select(list: Vec<Value>) -> Result<Option<Update>> {
        let artifacts: Artifacts = serde_json::from_value(json!({"artifacts":list}))?;
        artifacts.select(
            &serde_json::from_value(run())?,
            target("windows", "x86_64").unwrap(),
        )
    }

    #[test]
    fn only_a_newer_successful_development_push_can_offer_an_update() {
        let latest = |r, current| {
            Runs {
                workflow_runs: vec![serde_json::from_value(r).unwrap()],
            }
            .newer(current)
        };
        assert_eq!(latest(run(), 106).unwrap().run_number, 107);
        for current in [0, 107, 108] {
            assert!(latest(run(), current).is_none());
        }
        for (field, bad) in [
            ("head_branch", json!("main")),
            ("event", json!("pull_request")),
            ("event", json!("workflow_dispatch")),
            ("status", json!("queued")),
            ("conclusion", json!("failure")),
            ("conclusion", Value::Null),
            ("path", json!(".github/workflows/release.yml")),
            ("head_sha", json!("x")),
            ("repository", json!({"id":2})),
            ("head_repository", json!({"id":3})),
        ] {
            let mut r = run();
            r[field] = bad;
            assert!(latest(r, 106).is_none(), "{field}");
        }
    }

    #[test]
    fn rejects_unverified_duplicate_expired_and_cross_run_packages() {
        assert_eq!(select(vec![artifact()]).unwrap().unwrap().id, 812);
        assert!(select(vec![artifact(), artifact()]).is_err());
        let mut wrong = artifact();
        wrong["name"] = json!("bododownload-android-arm64");
        assert!(select(vec![wrong]).unwrap().is_none());
        let mut expired = artifact();
        expired["expired"] = json!(true);
        assert!(select(vec![expired]).unwrap().is_none());
        for (key, bad) in [
            ("digest", Value::Null),
            ("digest", json!("sha256:short")),
            ("size_in_bytes", json!(0)),
            ("size_in_bytes", json!(MAX_BYTES + 1)),
        ] {
            let mut a = artifact();
            a[key] = bad;
            assert!(select(vec![a]).is_err(), "{key}");
        }
        for (key, bad) in [
            ("id", json!(555)),
            ("head_repository_id", json!(777)),
            ("head_branch", json!("main")),
            ("head_sha", json!("b".repeat(40))),
        ] {
            let mut a = artifact();
            a["workflow_run"][key] = bad;
            assert!(select(vec![a]).is_err(), "{key}");
        }
    }

    #[test]
    fn dev_signature_binds_the_package_to_the_successful_run() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let pair = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let key = pair.public_key().as_ref();
        let update = select(vec![artifact()]).unwrap().unwrap();
        let run: Run = serde_json::from_value(run()).unwrap();
        let mut message = json!({"repository":"BodoDownload/bododownload","branch":"development",
            "build":107,"run":732,"commit":run.head_sha,
            "artifacts":[{"name":"bododownload-windows-x64","id":812,"size":512,"sha256":update.digest}]});
        let sign = |body: &Value| {
            let data = serde_json::to_vec(body).unwrap();
            serde_json::to_vec(&json!({"manifest":STANDARD.encode(&data),
              "signature":STANDARD.encode(pair.sign(&data))}))
            .unwrap()
        };
        let good = sign(&message);
        verify(&good, key, &run, &update).unwrap();
        assert!(verify(&good, &PIN[12..], &run, &update).is_err());
        for (field, bad) in [
            ("repository", json!("another")),
            ("branch", json!("main")),
            ("build", json!(108)),
            ("run", json!(733)),
            ("commit", json!("b".repeat(40))),
        ] {
            let mut different = message.clone();
            different[field] = bad;
            assert!(verify(&sign(&different), key, &run, &update).is_err());
        }
        message["artifacts"][0]["sha256"] = json!("f".repeat(64));
        assert!(verify(&sign(&message), key, &run, &update).is_err());
    }

    #[test]
    fn linux_selects_only_the_matching_desktop_deb() {
        let run = serde_json::from_value(run()).unwrap();
        let mut arm = artifact();
        arm["name"] = json!("bododownload-linux-arm64");
        let mut x64 = artifact();
        x64["name"] = json!("bododownload-linux-x64");
        x64["id"] = json!(813);
        let packages: Artifacts = serde_json::from_value(json!({"artifacts":[arm, x64]})).unwrap();
        for (arch, id) in [("aarch64", 812), ("x86_64", 813)] {
            let target = target("linux", arch).unwrap();
            assert_eq!(packages.select(&run, target).unwrap().unwrap().id, id);
        }
        let previous: Artifacts = serde_json::from_value(json!({"artifacts":[arm]})).unwrap();
        assert!(previous
            .select(&run, target("linux", "x86_64").unwrap())
            .unwrap()
            .is_none());
    }

    #[test]
    fn every_tester_package_has_an_exact_architecture() {
        for (os, arch, suffix) in [
            ("ios", "aarch64", ".zip"),
            ("linux", "aarch64", ".deb"),
            ("linux", "x86_64", ".deb"),
            ("macos", "aarch64", ".dmg"),
            ("windows", "x86_64", ".exe"),
            ("android", "aarch64", ".apk"),
        ] {
            assert_eq!(target(os, arch).unwrap().suffix, suffix);
            assert!(target(os, "x86").is_none());
        }
        assert!(target("windows", "aarch64").is_none());
    }
}
