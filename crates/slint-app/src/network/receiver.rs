//! Receiver configuration and listener lifetime. Read and change settings while
//! holding the same receiver lock used by automatic address changes.
use crate::{platform, Session};
use bododownload_lan::{Host, HostConfig};
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use tokio::sync::MutexGuard;

use super::{pairing::name, save, view::show, Network, Result};

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Config {
    pub(super) enabled: bool,
    destination: Option<PathBuf>,
}

/// The chosen receiving folder, which a sandboxed app has to keep its access to.
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
pub(crate) fn folder(state: &std::path::Path) -> Option<PathBuf> {
    let saved = std::fs::read(state.join("lan/receive.json")).ok()?;
    serde_json::from_slice::<Config>(&saved).ok()?.destination
}

/// iOS can close the socket of a suspended app without changing its address.
pub(super) fn needs_rebind(bound: Option<Ipv4Addr>, ip: Option<Ipv4Addr>, listening: bool) -> bool {
    bound != ip || (bound.is_some() && !listening)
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

    fn receive_folder(&self, config: &Config) -> Result<PathBuf> {
        let folder = self.destination(config);
        folder.canonicalize().map_err(|_| {
            format!(
                "The receiving folder {} is unavailable. Choose another folder.",
                folder.display()
            )
            .into()
        })
    }

    fn local_ip(&self, host: Option<&Host>) -> Option<Ipv4Addr> {
        (self.address)(host.map(|host| *host.local_addr().ip()))
    }

    /// Why receiving is on but not running. Empty when there is nothing to explain.
    pub(super) fn receive_problem(&self, config: &Config, host: Option<&Host>) -> &'static str {
        if !config.enabled || host.is_some() {
            ""
        } else if self.receive_folder(config).is_err() {
            "The receiving folder is unavailable. Choose another folder."
        } else if self.local_ip(None).is_none() {
            "Receiving starts when you connect to a local network."
        } else {
            "Receiving could not start. BodoDownload keeps trying."
        }
    }

    pub(super) async fn start_receiver(&self) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        let config = self.config()?;
        if config.enabled {
            self.receive_folder(&config)?;
            // Opening the app offline is not an error. The address check starts it later.
            if let Some(ip) = self.local_ip(None) {
                self.bind(&mut receiver, config, Some(ip)).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn set_receiving(&self, enabled: bool) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        let ip = self.local_ip(receiver.as_ref());
        self.bind(
            &mut receiver,
            Config {
                enabled,
                ..self.config()?
            },
            ip,
        )
        .await
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(super) async fn set_folder(&self, folder: PathBuf) -> Result<()> {
        let mut receiver = self.receiver.lock().await;
        let ip = self.local_ip(receiver.as_ref());
        let config = Config {
            enabled: self.config()?.enabled,
            destination: Some(folder),
        };
        if config.enabled && ip.is_none() {
            // Keep the choice for the next network instead of asking again.
            self.receive_folder(&config)?;
            save(&self.registry.directory().join("receive.json"), &config)?;
            if let Some(old) = receiver.take() {
                old.stop().await?;
            }
            return Ok(());
        }
        self.bind(&mut receiver, config, ip).await
    }

    pub(super) async fn ensure_receiver(&self) -> Result<MutexGuard<'_, Option<Host>>> {
        let mut receiver = self.receiver.lock().await;
        if receiver.is_none() {
            let ip = self.local_ip(None);
            self.bind(
                &mut receiver,
                Config {
                    enabled: true,
                    ..self.config()?
                },
                ip,
            )
            .await?;
        }
        Ok(receiver)
    }

    async fn bind(
        &self,
        lock: &mut Option<Host>,
        config: Config,
        ip: Option<Ipv4Addr>,
    ) -> Result<()> {
        let path = self.registry.directory().join("receive.json");
        if !config.enabled {
            save(&path, &config)?;
            if let Some(old) = lock.take() {
                old.stop().await?;
            }
            return Ok(());
        }
        let destination = self.receive_folder(&config)?;
        let ip = ip.ok_or("Connect to a private network first.")?;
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

    /// Check for address changes without running any network discovery while idle.
    /// Read the preference under the receiver lock so Disable always wins.
    pub(super) async fn rebind_if_moved(&self) -> Result<()> {
        let mut host = self.receiver.lock().await;
        let config = self.config()?;
        if !config.enabled {
            return Ok(());
        }
        let ip = self.local_ip(host.as_ref());
        let bound = host.as_ref().map(|host| *host.local_addr().ip());
        let listening = match host.as_ref() {
            Some(host) if platform::MOBILE => host.is_listening().await,
            _ => true,
        };
        if !needs_rebind(bound, ip, listening) {
            return Ok(());
        }
        if let Some(old) = host.take() {
            old.stop().await?;
        }
        let result = if ip.is_some() {
            self.bind(&mut host, config, ip).await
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
