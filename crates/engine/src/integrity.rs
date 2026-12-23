//! Check server-supplied representation checksums before making a file visible.
//! Checksums detect corruption. They do not authenticate the origin.
use crate::{store, Error, Result};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine as _;
use reqwest::header::HeaderMap;
use ring::digest::{Context, SHA256, SHA512};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

pub fn parse_sha256(value: &str) -> std::result::Result<[u8; 32], &'static str> {
    const INVALID: &str = "expected 64 hexadecimal digits";
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(digest)
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Digests {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha512: Option<Vec<u8>>,
}

impl Digests {
    pub(crate) fn require_sha256(&mut self, expected: &[u8; 32]) -> Result<()> {
        merge_value(&mut self.sha256, expected)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sha256.is_none() && self.sha512.is_none()
    }

    // RFC 9530: a Content-Digest of a partial response covers only that
    // range, and a Repr-Digest covers the entire resource. RFC 3230 says the
    // same of Digest, but some servers hash each range instead. A value that
    // cannot be a checksum is ignored, as if the server had not sent one.
    pub(crate) fn from_headers(headers: &HeaderMap, full_body: bool) -> Result<Self> {
        let mut result = Self::default();
        for name in ["repr-digest", "digest", "content-digest"] {
            if name != "repr-digest" && !full_body {
                continue;
            }
            for value in headers.get_all(name) {
                let Ok(value) = value.to_str() else {
                    continue;
                };
                for entry in value.split(',') {
                    let (algorithm, raw) = entry.split_once('=').unwrap_or((entry, ""));
                    let (slot, len) = match algorithm.trim().to_ascii_lowercase().as_str() {
                        "sha-256" => (&mut result.sha256, 32),
                        "sha-512" => (&mut result.sha512, 64),
                        _ => continue,
                    };
                    let raw = raw.split(';').next().unwrap_or_default().trim();
                    let encoded = if name == "digest" {
                        Some(raw)
                    } else {
                        raw.strip_prefix(':').and_then(|s| s.strip_suffix(':'))
                    };
                    let decoded = encoded.and_then(|encoded| {
                        STANDARD
                            .decode(encoded)
                            .or_else(|_| STANDARD_NO_PAD.decode(encoded))
                            .ok()
                    });
                    let Some(decoded) = decoded.filter(|decoded| decoded.len() == len) else {
                        continue;
                    };
                    merge_value(slot, &decoded)?;
                }
            }
        }
        Ok(result)
    }

    pub(crate) fn merge(&mut self, other: &Self) -> Result<()> {
        if let Some(value) = &other.sha256 {
            merge_value(&mut self.sha256, value)?;
        }
        if let Some(value) = &other.sha512 {
            merge_value(&mut self.sha512, value)?;
        }
        Ok(())
    }

    pub(crate) async fn verify(
        self,
        path: PathBuf,
        stop: CancellationToken,
        progress: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        // Read the actual stage in file order, even for multi-connection and
        // resumed transfers. Never hash while holding the queue lock.
        tokio::task::spawn_blocking(move || {
            let mut file = store::open_regular_file(&path)?;
            // ring uses the SHA instructions of ARM chips. sha2 0.10 does not, and
            // took longer to check a large file than a fast connection to fetch it.
            let mut sha256 = self.sha256.as_ref().map(|_| Context::new(&SHA256));
            let mut sha512 = self.sha512.as_ref().map(|_| Context::new(&SHA512));
            let mut bytes = vec![0; 256 * 1024];
            loop {
                if stop.is_cancelled() {
                    return Err(Error::Stopped);
                }
                let n = file.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                if let Some(hash) = &mut sha256 {
                    hash.update(&bytes[..n]);
                }
                if let Some(hash) = &mut sha512 {
                    hash.update(&bytes[..n]);
                }
                progress.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
            }
            if sha256.is_some_and(|hash| Some(hash.finish().as_ref()) != self.sha256.as_deref())
                || sha512.is_some_and(|hash| Some(hash.finish().as_ref()) != self.sha512.as_deref())
            {
                return Err(Error::DigestMismatch);
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::Worker)?
    }
}

fn merge_value(slot: &mut Option<Vec<u8>>, value: &[u8]) -> Result<()> {
    match slot {
        None => *slot = Some(value.to_vec()),
        Some(old) if old != value => return Err(Error::InvalidDigest),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256, Sha512};

    #[tokio::test]
    async fn verification_counts_file_bytes_once_for_both_digests() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let data = vec![17; 2_000_123];
        std::fs::write(file.path(), &data).unwrap();
        let progress = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let digests = Digests {
            sha256: Some(Sha256::digest(&data).to_vec()),
            sha512: Some(Sha512::digest(&data).to_vec()),
        };
        digests
            .verify(
                file.path().to_owned(),
                CancellationToken::new(),
                progress.clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            progress.load(std::sync::atomic::Ordering::Relaxed),
            data.len() as u64
        );
    }

    #[test]
    fn unusable_claims_are_ignored_and_contradictory_ones_fail_closed() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("repr-digest", "sha-256=:AQ==:"),
            (
                "repr-digest",
                "sha-256=ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=",
            ),
            ("digest", "SHA-256"),
            // 64 hexadecimal digits are valid Base64 of the wrong length.
            (
                "digest",
                "SHA-256=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
        ] {
            headers.append(name, value.parse().unwrap());
        }
        headers.append(
            "digest",
            reqwest::header::HeaderValue::from_bytes(b"sha-256=\xff").unwrap(),
        );
        assert!(Digests::from_headers(&headers, true).unwrap().is_empty());
        let value = |bytes| {
            format!("sha-256=:{}:", STANDARD.encode(Sha256::digest(bytes)))
                .parse()
                .unwrap()
        };
        headers.insert("repr-digest", value(b"abc"));
        headers.insert("content-digest", value(b"xyz"));
        assert!(matches!(
            Digests::from_headers(&headers, true),
            Err(Error::InvalidDigest)
        ));
        assert!(Digests::from_headers(&headers, false).is_ok());
        headers.append("repr-digest", value(b"xyz"));
        assert!(matches!(
            Digests::from_headers(&headers, false),
            Err(Error::InvalidDigest)
        ));
    }

    #[test]
    fn a_digest_of_one_range_is_not_taken_for_the_whole_file() {
        let mut headers = HeaderMap::new();
        let value = format!("SHA-256={}", STANDARD.encode(Sha256::digest(b"a")));
        headers.insert("digest", value.parse().unwrap());
        assert!(Digests::from_headers(&headers, false).unwrap().is_empty());
        assert!(!Digests::from_headers(&headers, true).unwrap().is_empty());
    }
}
