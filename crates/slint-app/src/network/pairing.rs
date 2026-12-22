//! Pairing codes and bidirectional device enrollment.
#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::App;
use crate::{NetworkAction, PanelId, Session};
use bododownload_lan::{Host, PairingInvite};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer};
use std::net::SocketAddrV4;

use super::{Network, Result, Stop};

pub(super) fn name() -> String {
    #[cfg(target_os = "android")]
    return "Android phone".into();
    #[cfg(target_os = "ios")]
    return "iOS device".into();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    gethostname::gethostname()
        .to_string_lossy()
        .trim_end_matches(".local")
        .trim_end_matches(".lan")
        .replace('-', " ")
}

fn parse(text: &str) -> Result<PairingInvite> {
    let mut fields = text.split_whitespace();
    let invalid = "Paste the pairing code from the other device.";
    if text.len() > 8192 || fields.next() != Some("BODO1") {
        return Err(invalid.into());
    }
    let endpoint = fields.next().ok_or(invalid)?;
    let (address, certificate_ip) = match endpoint.split_once('@') {
        Some((address, ip)) => (address, Some(ip.parse()?)),
        None => (endpoint, None),
    };
    let address = address.parse::<SocketAddrV4>()?;
    let token = fields.next().ok_or(invalid)?;
    let certificate = fields.collect::<String>();
    if token.len() < 20
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || certificate.len() < 40
        || !certificate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    {
        return Err(invalid.into());
    }
    Ok(PairingInvite {
        address,
        certificate_ip,
        token: token.into(),
        certificate,
    })
}

pub(super) fn qr(text: &str) -> Result<Image> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    let side = code.width();
    let size = (side + 8) * 4;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(size as u32, size as u32);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % size) / 4, (i / size) / 4);
        let ink = (4..side + 4).contains(&x)
            && (4..side + 4).contains(&y)
            && code[(x - 4, y - 4)] == qrcode::Color::Dark;
        *pixel = if ink {
            Rgb8Pixel::new(17, 17, 16)
        } else {
            Rgb8Pixel::new(255, 255, 255)
        };
    }
    Ok(Image::from_rgb8(buffer))
}

impl Network {
    pub(super) async fn pair(&self, code: &str, both: bool) -> Result<()> {
        let invite = parse(code)?;
        let old = self.registry.existing(&invite)?;
        let back = if both {
            let receiver = self.ensure_receiver().await?;
            let host = receiver.as_ref().ok_or("Turn on receiving first.")?;
            if host.local_addr() == invite.address {
                return Err("Use the other device’s code.".into());
            }
            Some(host.return_invite(
                *invite.address.ip(),
                old.as_ref().and_then(|d| d.local_peer_id.as_deref()),
            )?)
        } else {
            None
        };
        let device = bododownload_lan::pair_with_return(invite, name(), back, old.as_ref()).await?;
        let paired = self.registry.remember(device)?;
        self.resume_tracking(&paired.id).await
    }

    /// The app never asks for copies, so its codes do not grant access to them.
    pub(super) async fn invite(&self) -> Result<String> {
        let guard = self.ensure_receiver().await?;
        let host = guard.as_ref().ok_or("Turn on receiving first.")?;
        let registry = self.registry.clone();
        let saved = self.registry.clone();
        let ui = self.ui.clone();
        let known = move |code: &PairingInvite| saved.existing(code).ok().flatten();
        let invite = host.invite_with_known_return(false, known, move |_, device| {
            let renewed = match device {
                Some(d) => registry.remember(d)?.id,
                None => String::new(),
            };
            let _ = ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                s.set_invite("".into());
                s.invoke_network(NetworkAction::Refresh, renewed.into());
                if s.get_opened() && s.get_panel() == PanelId::PairDevice {
                    s.invoke_dismiss();
                }
                s.invoke_act(crate::ActionId::Notify, "Device paired".into());
            });
            Ok(())
        })?;
        let mut endpoint = invite.address.to_string();
        if let Some(ip) = invite.certificate_ip {
            endpoint.push('@');
            endpoint.push_str(&ip.to_string());
        }
        Ok(format!(
            "BODO1 {} {} {}",
            endpoint, invite.token, invite.certificate
        ))
    }

    pub(super) async fn remove_device(&self, id: &str) -> Result<()> {
        self.stop_sending.send_replace(Stop::To(id.to_owned()));
        let outgoing = self.registry.list()?.into_iter().find(|d| d.id == id);
        let incoming = match &outgoing {
            Some(d) => d.local.clone(),
            None => Some(id.into()),
        };
        if let Some(peer) = incoming {
            let lock = self.receiver.lock().await;
            match lock.as_ref() {
                Some(host) => host.revoke(&peer)?,
                None => Host::revoke_saved(&self.registry.directory().join("host"), &peer)?,
            };
        }
        if outgoing.is_some() {
            self.registry.forget(id)?;
        }
        self.forget_jobs(id).await
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn scanned(app: &App, text: String) {
    let s = app.global::<Session>();
    if s.get_panel() != PanelId::PairDevice
        || !s.get_opened()
        || s.get_show_code()
        || s.get_network_busy()
    {
        return;
    }
    if text.is_empty() {
        s.invoke_act(
            crate::ActionId::Notify,
            "Allow the camera to scan the code, or paste the code instead.".into(),
        );
    } else if parse(&text).is_err() {
        s.invoke_act(
            crate::ActionId::Notify,
            "Scan the BodoDownload code from the other device.".into(),
        );
    } else {
        s.set_code(text.clone().into());
        s.invoke_network(NetworkAction::Pair, text.into());
    }
}
