//! Capture only the input needed by a command before leaving the UI thread.
//! A later reply may arrive after the user has opened a different panel.
use crate::{ActionId, NetworkAction, PanelId, Session, Setting};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::path::PathBuf;

use super::{
    pairing::{link, name, qr},
    submission::{sent, Draft},
    view::View,
    Network, Result,
};

pub(super) enum Request {
    Start,
    Refresh(String),
    Receiving(bool),
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Folder(PathBuf),
    Pair {
        code: String,
        both: bool,
    },
    Invite,
    Remove(String),
    Hide(String),
    Poll,
    Send(Draft),
    Handoff {
        peer: String,
        download: String,
    },
}

impl Request {
    pub(super) fn capture(s: &Session, action: NetworkAction, id: String) -> Option<Self> {
        Some(match action {
            NetworkAction::Start => Self::Start,
            NetworkAction::Refresh => Self::Refresh(id),
            NetworkAction::Enable => Self::Receiving(true),
            NetworkAction::Disable => Self::Receiving(false),
            // The folder dialog submits this request when it closes.
            NetworkAction::Folder => return None,
            NetworkAction::Pair => Self::Pair {
                code: id,
                both: s.get_both_ways(),
            },
            NetworkAction::Invite => Self::Invite,
            NetworkAction::Remove => Self::Remove(id),
            NetworkAction::Hide => Self::Hide(id),
            NetworkAction::Poll if s.get_polling() => return None,
            NetworkAction::Poll => Self::Poll,
            NetworkAction::Send => Self::Send(Draft::read(s)),
            NetworkAction::Handoff => {
                let download = s.get_detail().id.to_string();
                if s.get_network_busy()
                    || s.get_busy()
                    || !s.get_sending().is_empty()
                    || download.is_empty()
                {
                    return None;
                }
                Self::Handoff { peer: id, download }
            }
            NetworkAction::Scan => {
                #[cfg(target_os = "android")]
                crate::android::dispatch("scan", "");
                #[cfg(target_os = "ios")]
                crate::ios::scan();
                return None;
            }
        })
    }

    pub(super) fn set_busy(&self, s: &Session, busy: bool) {
        match self {
            Self::Poll => s.set_polling(busy),
            // This can take hours. The engine reserves the download, so the
            // rest of the app stays usable.
            Self::Handoff { download, .. } => {
                s.set_sending(if busy { download.as_str() } else { "" }.into());
                s.invoke_act(ActionId::Refresh, "".into());
            }
            _ => s.set_network_busy(busy),
        }
        if matches!(self, Self::Send(_)) {
            s.set_busy(busy);
        }
    }

    /// Start only asks devices whose downloads failed, as they may have retried them.
    pub(super) fn devices_to_check(&self, view: &View) -> Vec<String> {
        let all = match self {
            Self::Refresh(_) | Self::Pair { .. } | Self::Receiving(_) => true,
            Self::Start => false,
            _ => return Vec::new(),
        };
        view.devices
            .iter()
            .filter(|device| all || view.has_failed(&device.id))
            .map(|device| device.id.clone())
            .collect()
    }

    pub(super) async fn run(&self, net: &Network) -> Result<Option<String>> {
        match self {
            Self::Start => net.start_receiver().await?,
            Self::Refresh(peer) if !peer.is_empty() => net.resume_tracking(peer).await?,
            Self::Refresh(_) => (),
            Self::Receiving(enabled) => net.set_receiving(*enabled).await?,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::Folder(path) => net.set_folder(path.clone()).await?,
            Self::Pair { code, both } => {
                let paired_back = net.pair(code, *both).await?;
                return Ok((*both && !paired_back).then(|| {
                    "Paired one way. The other device couldn’t connect back. Allow local network access there, then pair again.".into()
                }));
            }
            Self::Invite => return net.invite().await.map(Some),
            Self::Remove(peer) => net.remove_device(peer).await?,
            Self::Hide(id) => net.hide(id).await?,
            Self::Poll => net.poll().await?,
            Self::Send(draft) => net.send(draft).await?,
            Self::Handoff { peer, download } => net.handoff(peer, download).await?,
        }
        Ok(None)
    }

    pub(super) fn finish(&self, s: &Session, result: Result<Option<String>>) {
        match (self, result) {
            (_, Err(error)) => s.invoke_act(ActionId::Notify, error.to_string().into()),
            (Self::Invite, Ok(Some(code)))
                if s.get_opened() && s.get_panel() == PanelId::PairDevice && s.get_show_code() =>
            {
                match qr(&link(&code, &name())) {
                    Ok(image) => {
                        s.set_qr(image);
                        s.set_invite(code.into());
                        s.set_expires(120);
                    }
                    Err(error) => s.invoke_act(ActionId::Notify, error.to_string().into()),
                }
            }
            (Self::Pair { .. }, Ok(problem)) => {
                if s.get_opened()
                    && matches!(s.get_panel(), PanelId::PairDevice | PanelId::ConnectDevice)
                {
                    s.invoke_dismiss();
                }
                let note = problem.unwrap_or_else(|| "Device paired".into());
                s.invoke_act(ActionId::Notify, note.into());
            }
            (Self::Handoff { download, .. }, Ok(_)) => {
                if s.get_opened()
                    && s.get_panel() == PanelId::Details
                    && s.get_setting() == Setting::Handoff
                    && s.get_detail().id == download.as_str()
                {
                    s.invoke_cancel_setting();
                    s.invoke_dismiss();
                }
                s.invoke_act(
                    ActionId::Notify,
                    "Sent to paired device. This copy stays paused.".into(),
                );
            }
            (Self::Send(draft), Ok(_)) => sent(s, draft),
            _ => (),
        }
    }
}
