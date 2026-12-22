use super::*;

// A Tauri signer fixture made with a disposable test key. No private key is needed.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ1MDI0OEI1RDQ4QzdDRUYKUldUdmZJelV0VWdDMVQ2Smd5RlhEc2lWL0pTbkxiL0tlRW5JY2lKMkxiVDNCTnJiakJ4ZEdGeWgK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUdmZJelV0VWdDMVRnUHMrSEUyMGE4N2d4MGdjTHdXM0JkVnBlOWkvLyttZjRBdDJIMzU3NVI3b3ZVZmdlcXpFZGFKRlhBMTFUZzlKTk4rbXMvbGp1clY2by80aGVUQ1FVPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3MjA1MTE5CWZpbGU6bGF0ZXN0Lmpzb24JdmVyc2lvbjoxLjEwLjAKdjFDRjVEZW56VTV1SU03SUxyemZHeG9vR2JJSlNLb291UnhjQUpJbTBhQnpRTUVpMlcxNXRBVVZNQnd3OUkwZDZIZmJWNlM2QWxlY1RUY2dLNUhTRHc9PQo=";
const BODY: &str = r#"{"version":"1.10.0","minimumVersion":"1.2.0","platforms":{"linux-aarch64":{"url":"https://github.com/BodoDownload/bododownload/releases/download/v1.10.0/bododownload-v1.10.0-linux-arm64.deb","signature":""}}}"#;

fn feed() -> Feed {
    Feed {
        body: BODY.to_owned(),
        signature: SIGNATURE.to_owned(),
    }
}

#[test]
fn signed_policy_compares_versions_numerically_and_includes_the_minimum() {
    let release = feed().parse(Some(PUBLIC_KEY)).unwrap();
    let linux = target("linux", "aarch64").unwrap();
    assert!(release.available(&Version::new(1, 9, 0), linux).is_some());
    assert!(release.available(&Version::new(1, 10, 0), linux).is_none());
    assert!(release.available(&Version::new(2, 0, 0), linux).is_none());
    assert!(release.required(&Version::new(1, 1, 9), true));
    assert!(!release.required(&Version::new(1, 2, 0), true));
    assert!(!release.required(&Version::new(1, 1, 9), false));
}

#[test]
fn rejects_modified_policy_or_missing_signature() {
    let mut modified = feed();
    modified.body = modified.body.replace("1.2.0", "1.10.0");
    assert!(modified.parse(Some(PUBLIC_KEY)).is_err());
    let mut unsigned = feed();
    unsigned.signature.clear();
    assert!(unsigned.parse(Some(PUBLIC_KEY)).is_err());
}

#[test]
fn never_offer_a_missing_platform_untrusted_url_or_impossible_version() {
    let mut release = feed().parse(None).unwrap();
    let linux = target("linux", "aarch64").unwrap();
    let current = Version::new(1, 0, 0);
    assert!(target("linux", "x86").is_none());
    assert!(release
        .available(&current, target("android", "aarch64").unwrap())
        .is_none());
    release.minimum_version = Some(Version::new(2, 0, 0));
    assert!(release.available(&current, linux).is_none());
    release.minimum_version = None;
    assert!(release.available(&current, linux).is_some());
    assert!(!release.required(&current, true));
    let artifact = release.platforms.get_mut(linux.key).unwrap();
    artifact.url = artifact
        .url
        .replace("github.com/", "github.com.attacker.invalid/");
    assert!(release.available(&current, linux).is_none());
}

#[test]
fn linux_requires_the_exact_architecture_in_the_key_and_url() {
    let mut release = feed().parse(Some(PUBLIC_KEY)).unwrap();
    let current = Version::new(1, 0, 0);
    let arm = target("linux", "aarch64").unwrap();
    let x64 = target("linux", "x86_64").unwrap();
    assert!(release.available(&current, x64).is_none());
    let mut deb = release.platforms.remove(arm.key).unwrap();
    let arm_url = deb.url.clone();
    deb.url = asset(&release.version, "linux-x64.deb");
    release.platforms.insert("linux-x86_64".into(), deb);
    assert!(release.available(&current, arm).is_none());
    assert!(release.available(&current, x64).is_some());
    release.platforms.get_mut(x64.key).unwrap().url = arm_url;
    assert!(release.available(&current, x64).is_none());
}

#[cfg(all(feature = "desktop-updater", any(windows, target_os = "macos")))]
#[test]
fn repeated_checks_recognize_a_staged_package_without_consuming_it() {
    let dir = tempfile::tempdir().unwrap();
    let release = feed().parse(Some(PUBLIC_KEY)).unwrap();
    let linux = target("linux", "aarch64").unwrap();
    let artifact = release.available(&Version::new(1, 0, 0), linux).unwrap();
    let staged = |version: &Version, artifact: &Artifact| {
        is_pending(dir.path(), PUBLIC_KEY, version, artifact)
    };
    assert!(!staged(&release.version, artifact));
    persist(dir.path(), &feed(), b"package").unwrap();
    assert!(staged(&release.version, artifact));
    // A newer release or a rebuilt package has to be downloaded.
    assert!(!staged(&Version::new(1, 11, 0), artifact));
    let rebuilt = Artifact {
        url: artifact.url.clone(),
        signature: "rebuilt".into(),
    };
    assert!(!staged(&release.version, &rebuilt));
    assert!(take_pending(dir.path()).unwrap().is_some());
    assert!(!staged(&release.version, artifact));
}

#[test]
fn preview_and_build_metadata_never_trigger_updates() {
    for version in ["1.10.0-rc.1", "1.10.0+build.2"] {
        let mut test = feed();
        test.body = test.body.replace("1.10.0", version);
        let release = test.parse(None).unwrap();
        assert!(release
            .available(&Version::new(1, 0, 0), target("linux", "aarch64").unwrap())
            .is_none());
    }
}
