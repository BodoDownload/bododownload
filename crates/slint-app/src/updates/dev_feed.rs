//! Trust metadata only from the public GitHub Actions API for this repository.
//! No GitHub credentials, stable keys, tags or release feeds are used here.
use super::{fetch, Client, Deserialize, Result};
use std::time::Duration;

const REPO: u64 = 1494130157;
const API: &str = "https://api.github.com/repos/BodoDownload/bododownload/actions";
const RUNS: &str =
    "workflows/package.yml/runs?branch=development&event=push&status=success&per_page=5";
const LIMIT: usize = 256 * 1024;
pub(super) const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) struct Package {
    name: &'static str,
    pub(super) suffix: &'static str,
}

pub(super) fn target(os: &str, arch: &str) -> Option<Package> {
    let (name, suffix) = match (os, arch) {
        ("windows", "x86_64") => ("windows-x64", ".exe"),
        ("macos", "aarch64") => ("macos-arm64", ".dmg"),
        ("linux", "aarch64") => ("linux-arm64", ".deb"),
        ("android", "aarch64") => ("android-arm64", ".apk"),
        ("ios", "aarch64") => ("ios-simulator-arm64", ".zip"),
        _ => return None,
    };
    Some(Package { name, suffix })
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
    fn select(self, run: &Run, package: Package) -> Result<Option<Update>> {
        let name = format!("bododownload-{}", package.name);
        let mut matches = self.artifacts.into_iter().filter(|a| a.name == name);
        let Some(item) = matches.next() else {
            return Ok(None);
        };
        let origin = item.workflow_run;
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
    artifacts.select(&run, package)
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
    fn every_tester_package_has_an_exact_architecture() {
        for (os, arch, suffix) in [
            ("ios", "aarch64", ".zip"),
            ("linux", "aarch64", ".deb"),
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
