//! The App Store owns this channel. Never point it at a desktop installer.
use bododownload_update_policy::{fetch, release_feed, Action, Offer, Release, Result};
use objc2_foundation::{NSLocale, NSLocaleCountryCode, NSString};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;
use std::sync::Mutex;

// A failed policy fetch says nothing about the minimum version. Keep applying
// the last verified one, so a network error cannot lift a required update.
static POLICY: Mutex<Option<Release>> = Mutex::new(None);

fn latest_policy(known: &mut Option<Release>, fetched: Option<Release>) -> Option<&Release> {
    if fetched.is_some() {
        *known = fetched;
    }
    known.as_ref()
}

#[derive(Deserialize)]
struct Lookup {
    results: Vec<Listing>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    track_id: u64,
    bundle_id: String,
    version: String,
}

impl Lookup {
    fn available(&self, id: u64, current: &Version) -> Option<Version> {
        let listing = self
            .results
            .iter()
            .find(|item| item.track_id == id && item.bundle_id == "com.bododownload.client")?;
        let mut version = listing.version.clone();
        if version.matches('.').count() == 1 {
            version.push_str(".0");
        }
        let version = Version::parse(&version).ok()?;
        (version.pre.is_empty()
            && version.build.is_empty()
            && version.cmp_precedence(current).is_gt())
        .then_some(version)
    }
}

fn required(release: &Release, current: &Version, available: &Version) -> bool {
    release.required(current, true)
        && release
            .minimum_version
            .as_ref()
            .is_some_and(|min| min <= available && min <= &release.version)
}

// The locale key is available on every supported iOS and macOS version.
fn store_country(locale: &NSLocale) -> String {
    // SAFETY: Foundation exports this immutable key for the lifetime of the process.
    let key = unsafe { NSLocaleCountryCode };
    locale
        .objectForKey(key)
        .and_then(|value| value.downcast_ref::<NSString>().map(ToString::to_string))
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .unwrap_or_else(|| "US".into())
}

pub(super) async fn check(
    client: &Client,
    current: &Version,
    key: Option<&str>,
) -> Result<Option<Offer>> {
    #[cfg(target_os = "ios")]
    let id: u64 = 6847893656;
    #[cfg(target_os = "macos")]
    let id: u64 = option_env!("MAC_APP_STORE_ID")
        .ok_or("Missing Mac App Store ID")?
        .parse()?;
    let country = store_country(&NSLocale::currentLocale());
    let entity = if cfg!(target_os = "ios") {
        "software"
    } else {
        "macSoftware"
    };
    let url = format!("https://itunes.apple.com/lookup?id={id}&country={country}&entity={entity}");
    let lookup: Lookup = serde_json::from_slice(&fetch(client, &url, 256 * 1024, 10).await?)?;
    let Some(version) = lookup.available(id, current) else {
        return Ok(None);
    };

    // App Review and store rollouts can lag the direct release. Only a verified
    // floor already satisfied by Apple's own listing can require an update.
    let required = if let Some(key) = key {
        let fetched = release_feed(client, Some(key)).await.ok();
        let mut known = POLICY.lock().unwrap();
        latest_policy(&mut known, fetched.map(|(_, release)| release))
            .is_some_and(|release| required(release, current, &version))
    } else {
        false
    };
    Ok(Some(Offer {
        version,
        required,
        action: Action::Store,
        url: format!("https://apps.apple.com/app/id{id}"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn country_lookup_uses_the_region_and_keeps_the_fallback() {
        let locale = |name| NSLocale::localeWithLocaleIdentifier(&NSString::from_str(name));
        assert_eq!(store_country(&locale("fr_CA")), "CA");
        assert_eq!(store_country(&locale("es_419")), "US");
    }

    #[test]
    fn store_listing_must_match_both_identifiers_and_be_newer() {
        let mut lookup = Lookup {
            results: vec![Listing {
                track_id: 12,
                bundle_id: "com.bododownload.client".into(),
                version: "1.3".into(),
            }],
        };
        let installed = Version::new(1, 1, 1);
        assert_eq!(
            lookup.available(12, &installed),
            Some(Version::new(1, 3, 0))
        );
        assert!(lookup.available(12, &Version::new(1, 3, 0)).is_none());
        assert!(lookup.available(13, &installed).is_none());
        lookup.results[0].bundle_id = "com.example".into();
        assert!(lookup.available(12, &installed).is_none());
    }

    #[test]
    fn a_direct_release_cannot_force_an_update_before_apple_publishes_it() {
        let policy = Release {
            version: Version::new(2, 0, 0),
            minimum_version: Some(Version::new(1, 4, 0)),
            platforms: Default::default(),
        };
        let installed = Version::new(1, 1, 1);
        assert!(!required(&policy, &installed, &Version::new(1, 3, 0)));
        assert!(required(&policy, &installed, &Version::new(1, 4, 0)));
    }

    #[test]
    fn an_unreachable_policy_keeps_the_last_minimum_version() {
        let policy = |minimum| {
            Some(Release {
                version: Version::new(2, 0, 0),
                minimum_version: Some(minimum),
                platforms: Default::default(),
            })
        };
        let installed = Version::new(1, 1, 1);
        let listed = Version::new(2, 0, 0);
        let mut known = None;
        let mut check = |fetched| {
            latest_policy(&mut known, fetched)
                .is_some_and(|release| required(release, &installed, &listed))
        };
        assert!(!check(None));
        assert!(check(policy(Version::new(1, 4, 0))));
        assert!(check(None));
        assert!(!check(policy(Version::new(0, 0, 0))));
        assert!(!check(None));
    }
}
