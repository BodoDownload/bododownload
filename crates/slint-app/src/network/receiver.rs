//! Receiver configuration and listener lifetime. Read and change settings while
//! holding the same receiver lock used by automatic address changes.
use crate::{platform, Session};
use bododownload_lan::{Host, HostConfig};
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;
use std::{
    net::{SocketAddrV4, UdpSocket},
    path::PathBuf,
};
use tokio::sync::MutexGuard;

use super::{pairing::name, save, view::show, Network, Result};

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Config {
    enabled: bool,
    destination: Option<PathBuf>,
}

impl Network {
    pub(super) fn config(&self) -> Result<Config> {
        let file = self.registry.directory().join("receive.json");
        Ok(if file.exists() {
            serde_json::from_slice(&std::fs::read(file)?)?
        } else {
            Config::default()
        })
    }

    pub(super) fn destination(&self, config: &Config) -> PathBuf {
        if platform::MOBILE {
            return self.downloads.clone();
        }
        config
            .destination
            .clone()
            .unwrap_or_else(|| self.downloads.clone())
    }

    fn local_ip() -> Result<std::net::Ipv4Addr> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.connect("192.168.255.254:9")?;
        let std::net::IpAddr::V4(ip) = socket.local_addr()?.ip() else {
            return Err("Connect to a local network.".into());
        };
        if !ip.is_private() && !ip.is_link_local() {
            return Err("Connect to a private network first.".into());
        }
        Ok(ip)
    }

    pub(super) async fn start_receiver(&self) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        let config = self.config()?;
        if config.enabled {
            self.bind(&mut receiver, config).await?;
        }
        Ok(())
    }

    pub(super) async fn set_receiving(&self, enabled: bool) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        self.bind(
            &mut receiver,
            Config {
                enabled,
                ..self.config()?
            },
        )
        .await
    }

    pub(super) async fn set_folder(&self, folder: PathBuf) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        self.bind(
            &mut receiver,
            Config {
                enabled: true,
                destination: Some(folder),
            },
        )
        .await
    }

    pub(super) async fn ensure_receiver(&self) -> Result<MutexGuard<'_, Option<Host>>> {
        let mut receiver = self.receiver.lock().await;
        if receiver.is_none() {
            self.bind(
                &mut receiver,
                Config {
                    enabled: true,
                    ..self.config()?
                },
            )
            .await?;
        }
        Ok(receiver)
    }

    async fn bind(&self, lock: &mut Option<Host>, config: Config) -> Result<()> {
        let path = self.registry.directory().join("receive.json");
        if !config.enabled {
            save(&path, &config)?;
            if let Some(old) = lock.take() {
                old.stop().await?;
            }
            return Ok(());
        }
        let destination = self.destination(&config).canonicalize()?;
        let ip = Self::local_ip()?;
        if let Some(old) = lock.take() {
            old.stop().await?;
        }
        let host = Host::start(
            self.engine.clone(),
            HostConfig {
                bind: SocketAddrV4::new(ip, 47631),
                destination,
                state_directory: self.registry.directory().join("host"),
                device_name: name(),
                reserve_bytes: 2 * 1024 * 1024 * 1024,
            },
        )
        .await?;
        save(&path, &config)?;
        let mut arrivals = host.accepted_downloads();
        let ui = self.ui.clone();
        tokio::spawn(async move {
            while arrivals.changed().await.is_ok() {
                if ui
                    .upgrade_in_event_loop(|app| {
                        app.global::<Session>()
                            .invoke_act(crate::ActionId::Refresh, "".into())
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        *lock = Some(host);
        Ok(())
    }

    /// Check for DHCP changes without running any network discovery while idle.
    /// Read the preference under the receiver lock so Disable always wins.
    pub(super) async fn rebind_if_moved(&self) -> Result<()> {
        let mut host = self.receiver.lock().await;
        let config = self.config()?;
        if !config.enabled {
            return Ok(());
        }
        let ip = Self::local_ip().ok();
        if host.as_ref().map(|host| *host.local_addr().ip()) == ip {
            return Ok(());
        }
        if let Some(old) = host.take() {
            old.stop().await?;
        }
        let result = if ip.is_some() {
            self.bind(&mut host, config).await
        } else {
            Ok(())
        };
        drop(host);
        let view = self.view().await?;
        let _ = self.ui.upgrade_in_event_loop(move |app| {
            let s = app.global::<Session>();
            s.set_invite("".into());
            show(&s, view);
        });
        result
    }
}
