use super::{Digests, Engine, Probe, Record, Url, Validator};
use reqwest::Version;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{sleep_until, Instant};

const MAX_AGE: Duration = Duration::from_secs(5);

/// The add dialog already validated the one-byte response. Reuse only its
/// metadata, never the body. Every subsequent range still sends If-Range.
pub(crate) struct Preview {
    expires: Instant,
    validator: Validator,
    version: Version,
    digests: Digests,
}

fn fresh(record: &Record) -> bool {
    record.remote.is_none()
        && record.expected_length.is_none()
        && record.validator.is_none()
        && !record.preserve_on_resume
        && !record.ready_to_publish
        && record.download.total_bytes.is_none()
        && record.download.bytes_written == 0
        && record.download.segments.is_empty()
}

pub(super) fn remember(
    engine: &Engine,
    url: &Url,
    length: u64,
    etag: String,
    version: Version,
    digests: Digests,
) {
    // A previously queued or paused item must do its own probe when it starts.
    let queue = engine.queue();
    if queue
        .records()
        .iter()
        .any(|record| record.download.url == url.as_str() && fresh(record))
    {
        return;
    }
    let expires = Instant::now() + MAX_AGE;
    *engine.inner.preview.lock().expect("link preview") = Some(Preview {
        expires,
        validator: Validator {
            resource: url.to_string(),
            length,
            etag,
        },
        version,
        digests,
    });
    // A dismissed dialog may leave behind a signed URL. Drop it even if
    // nothing else is downloaded, without keeping the engine alive.
    let inner = Arc::downgrade(&engine.inner);
    tokio::spawn(async move {
        sleep_until(expires).await;
        if let Some(inner) = inner.upgrade() {
            expire(&mut inner.preview.lock().expect("link preview"), expires);
        }
    });
}

fn expire(slot: &mut Option<Preview>, deadline: Instant) {
    if slot.as_ref().is_some_and(|hint| hint.expires <= deadline) {
        *slot = None;
    }
}

pub(super) fn take(engine: &Engine, record: &Record) -> Option<Probe> {
    if !fresh(record) {
        return None;
    }
    let mut slot = engine.inner.preview.lock().expect("link preview");
    expire(&mut slot, Instant::now());
    let hint = slot.take()?;
    if hint.validator.resource != record.download.url {
        return None;
    }
    Some(Probe::Ranges(hint.validator, hint.version, hint.digests))
}

#[test]
fn an_earlier_timer_cannot_clear_a_new_preview() {
    let expires = Instant::now() + MAX_AGE;
    let mut slot = Some(Preview {
        expires,
        validator: Validator {
            resource: "https://example.com/new".into(),
            length: 1,
            etag: "\"new\"".into(),
        },
        digests: Digests::default(),
        version: Version::HTTP_2,
    });
    expire(&mut slot, expires - Duration::from_millis(1));
    assert!(slot.is_some());
    expire(&mut slot, expires);
    assert!(slot.is_none());
}
