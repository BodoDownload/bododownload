use super::DeviceInfo;
use bododownload_lan::{Client, LanError, PairedDevice, PairingInvite};
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;

const DEVICES_FILE: &str = "devices.json";

type Result<T> = std::result::Result<T, LanError>;

pub(super) struct DeviceRegistry {
    directory: PathBuf,
    devices: Mutex<Option<Vec<Entry>>>,
}

#[derive(Clone)]
struct Entry {
    device: PairedDevice,
    client: Option<Client>,
}

impl Entry {
    fn new(device: PairedDevice) -> Self {
        Self {
            device,
            client: None,
        }
    }
}

impl DeviceRegistry {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            devices: Mutex::new(None),
        }
    }

    pub(super) fn directory(&self) -> &std::path::Path {
        &self.directory
    }

    pub(super) fn list(&self) -> Result<Vec<DeviceInfo>> {
        let mut registry = self.devices.lock().map_err(|_| LanError::Unavailable)?;
        Ok(self
            .load(&mut registry)?
            .iter()
            .map(|entry| DeviceInfo::from(&entry.device))
            .collect())
    }

    pub(super) fn client(&self, id: &str) -> Result<Client> {
        let mut registry = self.devices.lock().map_err(|_| LanError::Unavailable)?;
        let entry = self
            .load(&mut registry)?
            .iter_mut()
            .find(|entry| entry.device.peer_id == id)
            .ok_or(LanError::NotFound)?;
        if let Some(client) = &entry.client {
            return Ok(client.clone());
        }
        let client = Client::new(&entry.device)?;
        entry.client = Some(client.clone());
        Ok(client)
    }

    pub(super) fn paired(&self, id: &str) -> Result<PairedDevice> {
        let mut registry = self.devices.lock().map_err(|_| LanError::Unavailable)?;
        self.load(&mut registry)?
            .iter()
            .find(|entry| entry.device.peer_id == id)
            .map(|entry| entry.device.clone())
            .ok_or(LanError::NotFound)
    }

    /// Only replace the endpoint after authenticated discovery. Re-read the
    /// entry under the registry lock so a late reply cannot undo Forget or pair.
    pub(super) async fn reconnect(
        &self,
        id: &str,
    ) -> Result<(Client, bododownload_lan::SpaceStatus)> {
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

    pub(super) fn existing(&self, invite: &PairingInvite) -> Result<Option<PairedDevice>> {
        let mut registry = self.devices.lock().map_err(|_| LanError::Unavailable)?;
        Ok(self
            .load(&mut registry)?
            .iter()
            .find(|entry| {
                entry.device.address.port() == invite.address.port()
                    && entry.device.certificate == invite.certificate
            })
            .map(|entry| entry.device.clone()))
    }

    pub(super) fn remember(&self, device: PairedDevice) -> Result<DeviceInfo> {
        let info = DeviceInfo::from(&device);
        self.change(|entries| {
            entries.retain(|entry| {
                entry.device.address.port() != device.address.port()
                    || entry.device.certificate != device.certificate
            });
            entries.push(Entry::new(device));
        })?;
        Ok(info)
    }

    pub(super) fn forget(&self, id: &str) -> Result<bool> {
        self.change(|entries| {
            let before = entries.len();
            entries.retain(|entry| entry.device.peer_id != id);
            entries.len() != before
        })
    }

    fn load<'a>(&self, registry: &'a mut Option<Vec<Entry>>) -> Result<&'a mut Vec<Entry>> {
        match registry {
            Some(entries) => Ok(entries),
            None => Ok(registry.insert(self.read()?)),
        }
    }

    fn read(&self) -> Result<Vec<Entry>> {
        match fs::File::open(self.directory.join(DEVICES_FILE)) {
            Ok(file) => {
                let devices: Vec<PairedDevice> = serde_json::from_reader(BufReader::new(file))?;
                Ok(devices.into_iter().map(Entry::new).collect())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn change<T>(&self, update: impl FnOnce(&mut Vec<Entry>) -> T) -> Result<T> {
        let mut registry = self.devices.lock().map_err(|_| LanError::Unavailable)?;
        let current = self.load(&mut registry)?;
        let mut updated = current.clone();
        let result = update(&mut updated);
        self.replace_file(&updated)?;
        // Replacement is already visible if syncing its directory fails. Keep the registry in sync.
        *current = updated;
        #[cfg(unix)]
        fs::File::open(&self.directory)?.sync_all()?;
        Ok(result)
    }

    fn replace_file(&self, entries: &[Entry]) -> Result<()> {
        let devices: Vec<_> = entries.iter().map(|entry| &entry.device).collect();
        fs::create_dir_all(&self.directory)?;
        let mut staging = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(staging.as_file_mut(), &devices)?;
        staging.as_file_mut().flush()?;
        staging.as_file().sync_all()?;
        staging
            .persist(self.directory.join(DEVICES_FILE))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Public DER fixture for constructing a client without a live connection.
    const CERTIFICATE: &str = concat!(
        "MIIBgzCCASmgAwIBAgIUX/XR3abf4VzJcWsEmjMBrmUH28wwCgYIKoZIzj0EAwIwHzEd",
        "MBsGA1UEAwwUTEFOIHJlZ2lzdHJ5IGZpeHR1cmUwHhcNMjYxMjExMDU0MTU3WhcNMjYx",
        "MjE4MDU0MTU3WjAfMR0wGwYDVQQDDBRMQU4gcmVnaXN0cnkgZml4dHVyZTBZMBMGByqG",
        "SM49AgEGCCqGSM49AwEHA0IABN1voN43v9u0FRqu+ICy3vEeGIWBmwsa1rISM/OtNvIH",
        "M4rjQ8m+EOF0p+Du5V+/hzsxhtu2isQqsLynNkYPTo+jQzBBMB0GA1UdDgQWBBSBw5LV",
        "fUwoAOvigCsveM/zNCbR3zAPBgNVHRMBAf8EBTADAQH/MA8GA1UdEQQIMAaHBH8AAAEw",
        "CgYIKoZIzj0EAwIDSAAwRQIhALEDF9Hs/rFOouJdeWPePf9774qCuYJiFyrMMkYwvx9T",
        "AiBmBA+eNxiE46FUV/1m/SfoVvPaDIM8DiUVEd1TXXn5bA==",
    );

    fn device(id: &str, port: u16) -> PairedDevice {
        PairedDevice {
            local_peer_id: None,
            certificate_ip: None,
            address: std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port),
            certificate: CERTIFICATE.to_owned(),
            device_name: id.to_owned(),
            peer_id: id.to_owned(),
            token: format!("token-{id}"),
        }
    }

    fn ids(registry: &DeviceRegistry) -> Vec<String> {
        registry
            .list()
            .unwrap()
            .into_iter()
            .map(|info| info.id)
            .collect()
    }

    #[test]
    fn legacy_order_and_cached_clients_survive_changes_to_other_peers() {
        let directory = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(directory.path().to_owned());
        let legacy = [device("first", 4361), device("second", 4362)];
        fs::write(
            directory.path().join(DEVICES_FILE),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        assert_eq!(ids(&registry), ["first", "second"]);
        assert!(registry
            .devices
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .iter()
            .all(|entry| entry.client.is_none()));
        registry.client("first").unwrap();
        registry.client("second").unwrap();
        registry.remember(device("replacement", 4361)).unwrap();

        assert_eq!(ids(&registry), ["second", "replacement"]);
        assert!(matches!(registry.client("first"), Err(LanError::NotFound)));
        {
            let registry = registry.devices.lock().unwrap();
            let entries = registry.as_ref().unwrap();
            assert!(entries[0].client.is_some());
            assert!(entries[1].client.is_none());
        }
        registry.client("replacement").unwrap();
        assert!(registry.forget("replacement").unwrap());
        assert!(matches!(
            registry.client("replacement"),
            Err(LanError::NotFound)
        ));
        assert_eq!(
            ids(&DeviceRegistry::new(directory.path().to_owned())),
            ["second"]
        );
    }

    #[test]
    fn bad_legacy_data_is_left_intact_and_a_repaired_file_can_load() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(DEVICES_FILE);
        let registry = DeviceRegistry::new(directory.path().to_owned());
        fs::write(&path, b"broken").unwrap();
        assert!(matches!(
            registry.remember(device("added", 4361)),
            Err(LanError::Json(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"broken");

        fs::write(
            &path,
            serde_json::to_vec(&[device("restored", 4361)]).unwrap(),
        )
        .unwrap();
        assert_eq!(ids(&registry), ["restored"]);
        fs::write(&path, b"changed outside the registry").unwrap();
        registry.client("restored").unwrap();
        assert_eq!(ids(&registry), ["restored"]);
    }

    #[test]
    fn failed_persistence_keeps_the_previous_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("lan");
        let backup = root.path().join("backup");
        let registry = DeviceRegistry::new(directory.clone());
        registry.remember(device("first", 4361)).unwrap();
        registry.client("first").unwrap();
        fs::rename(&directory, &backup).unwrap();
        fs::write(&directory, b"file where the store directory should be").unwrap();

        assert!(matches!(registry.forget("first"), Err(LanError::Io(_))));
        assert_eq!(ids(&registry), ["first"]);
        assert!(registry.devices.lock().unwrap().as_ref().unwrap()[0]
            .client
            .is_some());

        fs::remove_file(&directory).unwrap();
        fs::rename(&backup, &directory).unwrap();
        assert_eq!(ids(&DeviceRegistry::new(directory.clone())), ["first"]);
        assert!(registry.forget("first").unwrap());
        assert!(ids(&DeviceRegistry::new(directory)).is_empty());
    }
}
