//! Chromium's framed native messaging protocol. No filesystem, process or UI
//! dependencies. The same examples exercise the extension and this decoder.
use serde::Deserialize;
use std::io::{self, Read, Write};
use std::time::Duration;
use url::Url;

/// The name is stable even when the app ID changes.
pub(crate) const HOST_NAME: &str = "com.bybodo.bododownload";
pub(super) const MAX_FRAME: usize = 64 * 1024;
// A capture holds a live Chrome request. A manual link can wait in the inbox.
pub(super) const OFFER_LIFETIME: Duration = Duration::from_secs(10 * 60);
const CAPTURE_LIFETIME: Duration = Duration::from_secs(13);

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Request {
    Probe,
    Offer {
        url: String,
        file_name: Option<String>,
        total_bytes: Option<u64>,
        #[serde(default)]
        captured: bool,
        expires_at_ms: Option<u64>,
        // Newer extensions keep Chrome's request paused for as long as the person takes.
        #[serde(default)]
        until_decided: bool,
    },
}

/// Validated values for the host process. Raw client fields stop here.
pub(super) struct OfferRequest {
    pub url: String,
    pub file_name: Option<String>,
    pub total_bytes: Option<u64>,
    pub captured: bool,
    pub expires_at_ms: Option<u64>,
}

/// Only offers have a terminal decision. A probe's ready reply can never
/// be published to an offer result file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    Accepted,
    Declined,
    Unavailable,
    Cancelled,
}

impl Delivery {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Unavailable => "unavailable",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn parse(status: &str) -> Option<Self> {
        [
            Self::Accepted,
            Self::Declined,
            Self::Unavailable,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|entry| entry.as_str() == status)
    }
}

pub(super) fn respond(
    data: &[u8],
    now: u64,
    launch: impl FnOnce(OfferRequest) -> io::Result<Delivery>,
    mut output: impl Write,
) -> io::Result<()> {
    let status = match serde_json::from_slice(data) {
        Ok(Request::Probe) => "ready",
        Ok(Request::Offer {
            url,
            file_name,
            total_bytes,
            captured,
            expires_at_ms,
            until_decided,
        }) => match checked_url(&url) {
            Some(url) => launch(OfferRequest {
                url: url.into(),
                file_name: file_name.filter(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 1024
                        && !name.chars().any(char::is_control)
                }),
                total_bytes: total_bytes.filter(|size| *size > 0),
                captured,
                expires_at_ms: offer_expiry(now, captured, expires_at_ms, until_decided),
            })
            .unwrap_or(Delivery::Unavailable),
            None => Delivery::Declined,
        }
        .as_str(),
        Err(_) => Delivery::Unavailable.as_str(),
    };
    let response = serde_json::to_vec(&serde_json::json!({ "status": status }))?;
    output.write_all(&(response.len() as u32).to_ne_bytes())?;
    output.write_all(&response)?;
    output.flush()
}

pub(super) fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut size = [0; 4];
    match input.read_exact(&mut size[..1]) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    input.read_exact(&mut size[1..])?;
    let size = u32::from_ne_bytes(size) as usize;
    if size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "browser message too large",
        ));
    }
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    Ok(Some(data))
}

pub(super) fn checked_url(raw: &str) -> Option<Url> {
    if raw.len() > 16 * 1024 || raw.chars().any(char::is_control) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn offer_expiry(
    now: u64,
    captured: bool,
    requested: Option<u64>,
    until_decided: bool,
) -> Option<u64> {
    if until_decided {
        return None;
    }
    Some(offer_limit(now, captured, requested))
}

// Older extensions give up on their own, so their offers must close first.
pub(super) fn offer_limit(now: u64, captured: bool, requested: Option<u64>) -> u64 {
    if captured {
        let limit = now.saturating_add(CAPTURE_LIFETIME.as_millis() as u64);
        requested.unwrap_or(limit).min(limit)
    } else {
        now.saturating_add(OFFER_LIFETIME.as_millis() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn examples() -> Value {
        serde_json::from_str(include_str!(
            "../../../../browser/chrome/test/native-messages.json"
        ))
        .unwrap()
    }

    // Exercise the same handler and native-endian framing as the real host.
    // The launch callback is the only substitute, so a test never starts the app.
    fn response(
        request: &Value,
        now: u64,
        launch: impl FnOnce(OfferRequest) -> io::Result<Delivery>,
    ) -> Value {
        let mut output = Vec::new();
        respond(
            &serde_json::to_vec(request).unwrap(),
            now,
            launch,
            &mut output,
        )
        .unwrap();
        let mut bytes = output.as_slice();
        let body = read_frame(&mut bytes).unwrap().unwrap();
        assert!(bytes.is_empty());
        serde_json::from_slice(&body).unwrap()
    }

    #[test]
    fn probes_and_rejected_requests_never_launch_the_app() {
        let samples = examples();
        assert_eq!(samples["host"], HOST_NAME);
        let probe = &samples["probe"];
        assert!(Delivery::parse(probe["reply"]["status"].as_str().unwrap()).is_none());
        for sample in std::iter::once(probe).chain(samples["rejected"].as_array().unwrap()) {
            let reply = response(
                &sample["request"],
                samples["nowMs"].as_u64().unwrap(),
                |_| {
                    panic!("unexpected app launch for {sample}");
                },
            );
            assert_eq!(reply, sample["reply"], "{sample}");
        }
    }

    #[test]
    fn current_and_legacy_offers_preserve_metadata_deadlines_and_decisions() {
        let samples = examples();
        let now = samples["nowMs"].as_u64().unwrap();
        for sample in samples["offers"].as_array().unwrap() {
            let request = &sample["request"];
            for decision in samples["decisions"].as_array().unwrap() {
                let expected = &decision["reply"];
                let mut delivered = false;
                let reply = response(request, now, |offer| {
                    delivered = true;
                    assert_eq!(offer.url, request["url"].as_str().unwrap());
                    assert_eq!(offer.file_name.as_deref(), request["fileName"].as_str());
                    assert_eq!(offer.total_bytes, request["totalBytes"].as_u64());
                    assert_eq!(
                        offer.captured,
                        request["captured"].as_bool().unwrap_or(false)
                    );
                    assert_eq!(offer.expires_at_ms, sample["deadlineMs"].as_u64());
                    Ok(Delivery::parse(expected["status"].as_str().unwrap()).unwrap())
                });
                assert!(delivered, "{sample}");
                assert_eq!(reply, *expected, "{sample}");
            }
        }
    }

    #[test]
    fn launch_failure_leaves_the_download_in_the_browser() {
        let samples = examples();
        let request = &samples["offers"][0]["request"];
        let reply = response(request, 1_000, |_| Err(io::ErrorKind::NotFound.into()));
        assert_eq!(reply, serde_json::json!({ "status": "unavailable" }));
    }

    #[test]
    fn rejects_oversized_frame_before_reading_a_body() {
        let size = (MAX_FRAME as u32 + 1).to_ne_bytes();
        let error = read_frame(&mut size.as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn older_extensions_keep_their_deadlines_and_newer_ones_wait_for_the_person() {
        let now = 1_000;
        assert_eq!(offer_expiry(now, true, None, false), Some(14_000));
        assert_eq!(offer_expiry(now, true, Some(u64::MAX), false), Some(14_000));
        assert_eq!(offer_expiry(now, true, Some(3_000), false), Some(3_000));
        assert_eq!(offer_expiry(now, false, Some(1), false), Some(601_000));
        assert_eq!(offer_expiry(now, false, None, false), Some(601_000));
        assert_eq!(offer_expiry(now, true, None, true), None);
        assert_eq!(offer_expiry(now, true, Some(3_000), true), None);
        assert_eq!(offer_expiry(now, false, None, true), None);
    }

    #[test]
    fn link_menu_and_legacy_requests_default_to_uncaptured() {
        let request: Request =
            serde_json::from_str(r#"{"action":"offer","url":"https://example.com/archive.zip"}"#)
                .unwrap();
        assert!(matches!(
            request,
            Request::Offer {
                captured: false,
                ..
            }
        ));
    }

    #[test]
    fn offer_rejects_non_http_and_credentialed_urls_and_drops_fragments() {
        assert!(checked_url("file:///example").is_none());
        assert!(checked_url("https://user:pass@example.com/example").is_none());
        assert_eq!(
            checked_url("https://example.com/example#fragment")
                .unwrap()
                .as_str(),
            "https://example.com/example"
        );
    }
}
