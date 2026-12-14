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
    assert!(target("linux", "x86_64").is_none());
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

#[test]
fn optional_updates_only_belong_to_a_live_native_queue() {
    for action in [Action::Download, Action::Store, Action::Restart] {
        let mut offer = Offer {
            version: Version::new(0, 1, 1),
            required: false,
            action,
            url: String::new(),
        };
        assert!(offer.matches("0.1.1", Surface::WebView, false));
        assert!(!offer.matches("0.1.1", Surface::Native, false));
        assert!(offer.matches("0.1.1", Surface::Native, true));
        assert!(!offer.matches("0.1.1", Surface::WebView, true));
        assert!(!offer.matches("0.1.0", Surface::Native, true));
        // An old badge cannot accept a new mandatory policy for the same version.
        offer.required = true;
        assert!(!offer.matches("0.1.1", Surface::Native, true));
        assert!(offer.matches("0.1.1", Surface::WebView, true));
        assert!(offer.matches("0.1.1", Surface::WebView, false));
    }
}
