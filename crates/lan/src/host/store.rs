//! Persist the listener identity and trusted peers together under one exclusive lock.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum_server::tls_rustls::RustlsConfig;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fs2::FileExt;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};

use crate::{LanError, PairedPeer};

const MAX_STATE: u64 = 64 * 1024;
pub(super) const MAX_PEERS: usize = 32;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Store {
    pub(super) identity: TlsIdentity,
    pub(super) peers: Vec<StoredPeer>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct TlsIdentity {
    pub(super) ip: Ipv4Addr,
    pub(super) certificate: String,
    private_key: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct StoredPeer {
    pub(super) peer: PairedPeer,
    pub(super) token_digest: [u8; 32],
}

impl Store {
    /// Only replace the in-memory grants after their durable update succeeds.
    pub(super) fn revoke(&mut self, path: &Path, peer_id: &str) -> Result<bool, LanError> {
        let mut updated = self.clone();
        updated
            .peers
            .retain(|record| record.peer.peer_id != peer_id);
        if updated.peers.len() == self.peers.len() {
            return Ok(false);
        }
        save_store(path, &updated)?;
        *self = updated;
        Ok(true)
    }
}

impl TlsIdentity {
    pub(super) fn generate(ip: Ipv4Addr) -> Result<Self, LanError> {
        let certificate = rcgen::generate_simple_self_signed(vec![ip.to_string()])
            .map_err(|_| LanError::Protocol)?;
        Ok(Self {
            ip,
            certificate: STANDARD.encode(certificate.cert.der()),
            private_key: STANDARD.encode(certificate.signing_key.serialize_der()),
        })
    }

    pub(super) fn rustls_config(&self) -> Result<RustlsConfig, LanError> {
        let cert = STANDARD
            .decode(&self.certificate)
            .map_err(|_| LanError::Protocol)?;
        let key = STANDARD
            .decode(&self.private_key)
            .map_err(|_| LanError::Protocol)?;
        let mut config = rustls::ServerConfig::builder_with_provider(crate::tls_provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| LanError::Protocol)?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert)],
                PrivatePkcs8KeyDer::from(key).into(),
            )
            .map_err(|_| LanError::Protocol)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(RustlsConfig::from_config(Arc::new(config)))
    }
}

pub(super) fn open_store(
    directory: &Path,
    ip: Ipv4Addr,
) -> Result<(PathBuf, Store, File), LanError> {
    let (path, store, lock) = read_store(directory)?;
    let store = match store {
        // Paired devices pin this certificate, so it stays when the address changes.
        // Without any, issue one for the new address. Apps up to 0.1.19 only accept
        // a certificate that names the address in the code.
        Some(existing) if existing.identity.ip == ip || !existing.peers.is_empty() => {
            return Ok((path, existing, lock));
        }
        _ => Store {
            identity: TlsIdentity::generate(ip)?,
            peers: Vec::new(),
        },
    };
    save_store(&path, &store)?;
    Ok((path, store, lock))
}

pub(super) fn read_store(directory: &Path) -> Result<(PathBuf, Option<Store>, File), LanError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)?;
    let metadata = directory.symlink_metadata()?;
    if !metadata.file_type().is_dir() || !private_permissions(&metadata) {
        return Err(LanError::InvalidInput(
            "The LAN settings folder must be private.".into(),
        ));
    }
    let state_path = directory.join("host.json");
    let lock_path = directory.join("host.lock");
    let mut lock_options = OpenOptions::new();
    lock_options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options.open(lock_path)?;
    FileExt::try_lock_exclusive(&lock).map_err(|_| LanError::Conflict)?;
    let store = match state_path.symlink_metadata() {
        Ok(metadata)
            if metadata.file_type().is_file()
                && private_permissions(&metadata)
                && metadata.len() <= MAX_STATE =>
        {
            let mut bytes = Vec::new();
            File::open(&state_path)?
                .take(MAX_STATE + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_STATE {
                return Err(LanError::Protocol);
            }
            let store: Store = serde_json::from_slice(&bytes)?;
            if store.peers.len() > MAX_PEERS {
                return Err(LanError::Protocol);
            }
            Some(store)
        }
        Ok(_) => return Err(LanError::Protocol),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    Ok((state_path, store, lock))
}

pub(super) fn save_store(path: &Path, store: &Store) -> Result<(), LanError> {
    let directory = path.parent().ok_or(LanError::Protocol)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(temp.as_file_mut(), store)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn private_permissions(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}
