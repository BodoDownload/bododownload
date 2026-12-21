//! The Slint session can recover a paired device after its address changes.
//! Keep network calls outside the registry lock and reject obsolete replies.
use super::{devices::DeviceRegistry, Network};
use bododownload_lan::{Client, LanError, PairedDevice, SpaceStatus};
use std::time::Duration;

impl DeviceRegistry {
    pub(super) fn paired(&self, id: &str) -> Result<PairedDevice, LanError> {
        self.with_entry(id, |device, _| Ok(device.clone()))
    }

    /// Only replace the endpoint after authenticated discovery. Re-read the
    /// entry under the registry lock so a late reply cannot undo Forget or pair.
    pub(super) async fn reconnect(&self, id: &str) -> Result<(Client, SpaceStatus), LanError> {
        let old = self.paired(id)?;
        let (found, client, status) = old.rediscover().await?;
        self.change(|entries| {
            let Some(entry) = entries.iter_mut().find(|entry| {
                entry.device.peer_id == id
                    && entry.device.token == old.token
                    && entry.device.certificate == old.certificate
                    && (entry.device.address == old.address
                        || entry.device.address == found.address)
            }) else {
                return Err(LanError::NotFound);
            };
            entry.device = found;
            entry.client = Some(client.clone());
            Ok(())
        })??;
        Ok((client, status))
    }
}

impl Network {
    pub(super) async fn connected(&self, id: &str) -> Result<(Client, SpaceStatus), LanError> {
        let client = self.registry.client(id)?;
        match tokio::time::timeout(Duration::from_secs(3), client.status()).await {
            Ok(Ok(status)) => Ok((client, status)),
            Ok(Err(LanError::Remote(error))) if error.code == "unauthorized" => {
                Err(LanError::Unauthorized)
            }
            Ok(Err(LanError::Network(_))) | Err(_) => self.registry.reconnect(id).await,
            Ok(Err(error)) => Err(error),
        }
    }
}

// A successful authenticated rediscovery can update the address itself.
// Failures at the old address say nothing about the new one.
pub(super) fn current_reply(old: &PairedDevice, current: &PairedDevice, success: bool) -> bool {
    current.token == old.token
        && current.certificate == old.certificate
        && (success || current.address == old.address)
}
