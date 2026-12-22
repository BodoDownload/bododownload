//! Shared HTTP response checks and retry decisions for probes, full bodies and ranges.
use crate::{Error, Result};
use reqwest::{
    header::{
        HeaderName, CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_RANGE, CONTENT_TYPE, ETAG,
        RETRY_AFTER,
    },
    Response,
};
use std::time::{Duration, SystemTime};
use tokio_util::sync::CancellationToken;

const MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ContentRange {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) total: u64,
}

pub(super) fn parse_content_range(response: &Response) -> Option<ContentRange> {
    let values = response.headers().get_all(CONTENT_RANGE);
    let mut headers = values.iter();
    let value = headers.next()?.to_str().ok()?;
    if headers.next().is_some() {
        return None;
    }
    parse_range(value)
}

fn parse_range(value: &str) -> Option<ContentRange> {
    let (unit, value) = value.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (extent, total) = value.split_once('/')?;
    let (start, end) = extent.split_once('-')?;
    let start = parse_decimal(start)?;
    let end = parse_decimal(end)?.checked_add(1)?;
    let total = parse_decimal(total)?;
    (start < end && end <= total).then_some(ContentRange { start, end, total })
}

fn parse_decimal(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub(super) fn strong_etag(response: &Response) -> Option<String> {
    let values = response.headers().get_all(ETAG);
    let mut headers = values.iter();
    let value = headers.next()?.to_str().ok()?;
    if headers.next().is_some()
        || value.len() < 2
        || !value.starts_with('"')
        || !value.ends_with('"')
        || value.as_bytes()[1..value.len() - 1].contains(&b'"')
    {
        return None;
    }
    Some(value.to_owned())
}

pub(super) fn check_full_body(response: &Response) -> Result<()> {
    // A broken origin may label a one-byte probe response 200 instead
    // of 206. Never publish its Content-Length as the whole file.
    if response.headers().contains_key(CONTENT_RANGE) {
        return Err(Error::InvalidRange);
    }
    check_encoding(response)
}

pub(super) fn check_encoding(response: &Response) -> Result<()> {
    if response
        .headers()
        .get_all(CONTENT_ENCODING)
        .iter()
        .all(|value| {
            value
                .to_str()
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case("identity"))
        })
    {
        Ok(())
    } else {
        Err(Error::UnsupportedEncoding)
    }
}

/// A page to read in the browser. Sites can also label a real file as HTML, but then ask the
/// browser to save it.
pub(super) fn is_web_page(response: &Response) -> bool {
    let is = |name: HeaderName, wanted: &str| {
        response.headers().get(name).is_some_and(|value| {
            // A file name after the semicolon can hold any bytes.
            let value = value.as_bytes().split(|byte| *byte == b';').next();
            value.is_some_and(|value| value.trim_ascii().eq_ignore_ascii_case(wanted.as_bytes()))
        })
    };
    (is(CONTENT_TYPE, "text/html") || is(CONTENT_TYPE, "application/xhtml+xml"))
        && !is(CONTENT_DISPOSITION, "attachment")
}

pub(super) fn network_error(error: reqwest::Error) -> Error {
    if error.is_redirect() || error.is_builder() {
        Error::InvalidUrl
    } else if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

pub(super) fn status_error(response: &Response) -> Error {
    let status = response.status().as_u16();
    if matches!(status, 408 | 429 | 500 | 502 | 503 | 504) {
        let delay = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| {
                parse_decimal(value).map(Duration::from_secs).or_else(|| {
                    let until = httpdate::parse_http_date(value).ok()?;
                    Some(until.duration_since(SystemTime::now()).unwrap_or_default())
                })
            })
            // Adding an unbounded delay to a clock can overflow.
            .map(|delay| delay.min(MAX_RETRY_AFTER));
        Error::RetryStatus(status, delay)
    } else {
        Error::HttpStatus(status)
    }
}

pub(super) fn retryable(error: &Error) -> bool {
    error.interrupted_network()
        || matches!(error, Error::RetryStatus(_, delay) if delay.is_none_or(|delay| delay <= Duration::from_secs(60)))
}

pub(super) async fn wait_to_retry(
    attempt: u32,
    error: &Error,
    stop: &CancellationToken,
) -> Result<()> {
    let backoff = Duration::from_millis(500 * (1 << attempt));
    let delay = if let Error::RetryStatus(_, Some(retry_after)) = error {
        backoff.max(*retry_after)
    } else {
        backoff
    };
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Stopped),
        _ = tokio::time::sleep(delay) => Ok(())
    }
}
