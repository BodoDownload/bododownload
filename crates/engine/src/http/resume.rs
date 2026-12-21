//! Validate saved byte ranges and replacement links against the original transfer.
use super::{
    get_range, inspect_stage, probe, read_chunk, stage_options, validate_stage_file, Probe,
    WRITE_BATCH_BYTES,
};
use crate::{
    integrity::Digests,
    model::{Record, Validator},
    store::stage_path,
    Engine, Error, Result, Segment,
};
use reqwest::Url;
use std::{io, time::Duration};
use tokio::io::{AsyncReadExt, AsyncSeekExt, BufReader};
use tokio_util::sync::CancellationToken;

/// Bytes compared at each end of a saved range when a fresh link names the same entity.
const REPLACEMENT_SAMPLE: u64 = 64 * 1024;

pub(crate) async fn verify_replacement(
    engine: &Engine,
    url: &Url,
    previous: &Record,
    stop: &CancellationToken,
) -> Result<(Validator, Digests)> {
    let original = previous
        .validator
        .as_ref()
        .ok_or(Error::NoResumableProgress)?;
    let required = durable_stage_size(previous, original.length)?;
    let path = stage_path(previous);
    if inspect_stage(&path).await?.is_none() {
        return Err(Error::InvalidStage);
    }
    let stage = stage_options()
        .read(true)
        .open(path)
        .await
        .map_err(stage_read_error)?;
    let metadata = stage.metadata().await?;
    validate_stage_file(&metadata)?;
    if !(required..=original.length).contains(&metadata.len()) {
        return Err(Error::InvalidStage);
    }

    let Probe::Ranges(candidate, _, mut digests) =
        tokio::time::timeout(Duration::from_secs(10), probe(engine, url, stop, true))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(replacement_error)?
    else {
        return Err(Error::ReplacementMismatch);
    };
    digests
        .merge(&previous.digests)
        .map_err(|_| Error::ReplacementMismatch)?;
    if &candidate == original {
        return Ok((candidate, digests));
    }
    if candidate.resource == original.resource || candidate.length != original.length {
        return Err(Error::ReplacementMismatch);
    }

    // Strong validators are scoped to a resource URL. Compare the durable bytes
    // directly when the fresh link resolves to a different resource.
    let final_url = Url::parse(&candidate.resource).map_err(|_| Error::InvalidUrl)?;
    let mut stage = BufReader::with_capacity(WRITE_BATCH_BYTES, stage);
    let mut buffer = vec![0; WRITE_BATCH_BYTES];
    // A renewed signature (same site and path, only the query changed) with the same strong
    // entity tag and length is the same file, the trust a plain resume gives an equal validator.
    // Both ends of every saved range are then enough. Any other new address compares it all.
    let same_entity = candidate.etag == original.etag
        && Url::parse(&original.resource)
            .is_ok_and(|url| url.origin() == final_url.origin() && url.path() == final_url.path());
    let mut checks = Vec::new();
    for segment in previous.download.segments.iter().filter(|s| s.written > 0) {
        let end = segment.start + segment.written;
        if same_entity && segment.written > 2 * REPLACEMENT_SAMPLE {
            checks.push((segment.start, segment.start + REPLACEMENT_SAMPLE));
            checks.push((end - REPLACEMENT_SAMPLE, end));
        } else {
            checks.push((segment.start, end));
        }
    }
    for (start, end) in checks {
        stage.seek(io::SeekFrom::Start(start)).await?;
        let mut response = get_range(engine, &final_url, &candidate, start, end, None, stop)
            .await
            .map_err(replacement_error)?;
        let headers = Digests::from_headers(
            response.response.headers(),
            start == 0 && end == candidate.length,
        )?;
        digests
            .merge(&headers)
            .map_err(|_| Error::ReplacementMismatch)?;
        let mut remaining = end - start;
        while let Some(chunk) = read_chunk(&mut response.response, stop).await? {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(Error::ReplacementMismatch)?;
            engine
                .wait_for_transfer_budget(chunk.len() as u64, stop)
                .await?;
            for bytes in chunk.chunks(buffer.len()) {
                let saved = &mut buffer[..bytes.len()];
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => return Err(Error::Stopped),
                    result = stage.read_exact(saved) => result.map_err(stage_read_error)?,
                };
                if saved != bytes {
                    return Err(Error::ReplacementMismatch);
                }
            }
        }
        if remaining != 0 {
            return Err(Error::IncompleteBody);
        }
    }
    Ok((candidate, digests))
}

pub(crate) async fn handoff_validator(engine: &Engine, url: &Url) -> Result<(Validator, Digests)> {
    let stop = CancellationToken::new();
    match tokio::time::timeout(Duration::from_secs(10), probe(engine, url, &stop, true))
        .await
        .map_err(|_| Error::Timeout)??
    {
        Probe::Ranges(validator, _, digests) => Ok((validator, digests)),
        Probe::Sequential(_) => Err(Error::ReplacementMismatch),
    }
}

pub(super) fn durable_stage_size(record: &Record, length: u64) -> Result<u64> {
    checkpoint_size(
        &record.download.segments,
        record.download.bytes_written,
        length,
    )
}

pub(crate) fn checkpoint_size(segments: &[Segment], expected: u64, length: u64) -> Result<u64> {
    if segments.len() > crate::model::MAX_STORED_SEGMENTS {
        return Err(Error::InvalidStage);
    }
    let mut previous_end = 0;
    let mut required = 0;
    let mut written = 0;
    for segment in segments {
        if segment.start != previous_end
            || segment.start >= segment.end
            || segment.end > length
            || segment.written > segment.end - segment.start
        {
            return Err(Error::InvalidStage);
        }
        previous_end = segment.end;
        if segment.written > 0 {
            written += segment.written;
            required = segment.start + segment.written;
        }
    }
    if previous_end != length || written != expected {
        return Err(Error::InvalidStage);
    }
    if written == 0 {
        return Err(Error::NoResumableProgress);
    }
    Ok(required)
}

pub(crate) fn has_reusable_stage(record: &Record) -> bool {
    let Some(validator) = &record.validator else {
        return false;
    };
    let Ok(required) = durable_stage_size(record, validator.length) else {
        return false;
    };
    std::fs::symlink_metadata(stage_path(record)).is_ok_and(|metadata| {
        validate_stage_file(&metadata).is_ok()
            && (required..=validator.length).contains(&metadata.len())
    })
}

fn stage_read_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof => Error::InvalidStage,
        _ => error.into(),
    }
}

pub(super) fn replacement_error(error: Error) -> Error {
    match error {
        Error::InvalidRange | Error::RangeIgnored | Error::UnsupportedEncoding => {
            Error::ReplacementMismatch
        }
        _ => error,
    }
}
