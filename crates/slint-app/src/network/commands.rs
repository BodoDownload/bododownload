//! Capture only the input needed by a command before leaving the UI thread.
//! A later reply may arrive after the user has opened a different panel.
use crate::{ActionId, NetworkAction, PanelId, Session};
use std::path::PathBuf;

use super::{
    pairing::qr,
    submission::{sent, Draft},
    Network, Result,
};

pub(super) enum Request {
    Start,
    Refresh(String),
    Receiving(bool),
    Folder(PathBuf),
    Pair { code: String, both: bool },
    Invite { allow_copy: bool },
    Remove(String),
    Hide(String),
    Poll,
    Send(Draft),
    Handoff { peer: String, download: String },
}

impl Request {
    pub(super) fn capture(s: &Session, action: NetworkAction, id: String) -> Option<Self> {
        Some(match action {
            NetworkAction::Start => Self::Start,
            NetworkAction::Refresh => Self::Refresh(id),
            NetworkAction::Enable => Self::Receiving(true),
            NetworkAction::Disable => Self::Receiving(false),
            NetworkAction::Folder => Self::Folder(folder(s)?),
            NetworkAction::Pair => Self::Pair {
                code: id,
                both: s.get_both_ways(),
            },
            NetworkAction::Invite => Self::Invite {
                allow_copy: s.get_allow_copy(),
            },
            NetworkAction::Remove => Self::Remove(id),
            NetworkAction::Hide => Self::Hide(id),
            NetworkAction::Poll if s.get_polling() => return None,
            NetworkAction::Poll => Self::Poll,
            NetworkAction::Send => Self::Send(Draft::read(s)),
            NetworkAction::Handoff => {
                let download = s.get_detail().id.to_string();
                if s.get_network_busy() || s.get_busy() || download.is_empty() {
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
        if matches!(self, Self::Poll) {
            s.set_polling(busy);
        } else {
            s.set_network_busy(busy);
        }
        if matches!(self, Self::Send(_) | Self::Handoff { .. }) {
            s.set_busy(busy);
        }
    }

    pub(super) fn check_devices(&self) -> bool {
        matches!(
            self,
            Self::Refresh(_) | Self::Pair { .. } | Self::Receiving(_)
        )
    }

    pub(super) async fn run(&self, net: &Network) -> Result<Option<String>> {
        match self {
            Self::Start => net.start_receiver().await?,
            Self::Refresh(peer) if !peer.is_empty() => net.resume_tracking(peer).await?,
            Self::Refresh(_) => (),
            Self::Receiving(enabled) => net.set_receiving(*enabled).await?,
            Self::Folder(path) => net.set_folder(path.clone()).await?,
            Self::Pair { code, both } => net.pair(code, *both).await?,
            Self::Invite { allow_copy } => return net.invite(*allow_copy).await.map(Some),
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
            (Self::Invite { .. }, Ok(Some(code)))
                if s.get_opened() && s.get_panel() == PanelId::PairDevice && s.get_show_code() =>
            {
                match qr(&code) {
                    Ok(image) => {
                        s.set_qr(image);
                        s.set_invite(code.into());
                        s.set_expires(120);
                    }
                    Err(error) => s.invoke_act(ActionId::Notify, error.to_string().into()),
                }
            }
            (Self::Pair { .. }, Ok(_)) => {
                if s.get_opened() && s.get_panel() == PanelId::PairDevice {
                    s.invoke_dismiss();
                }
                s.invoke_act(ActionId::Notify, "Device paired".into());
            }
            (Self::Handoff { download, .. }, Ok(_)) => {
                if s.get_opened()
                    && s.get_panel() == PanelId::Details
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

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn folder(s: &Session) -> Option<PathBuf> {
    let dir = rfd::FileDialog::new()
        .set_directory(s.get_receive_folder().as_str())
        .pick_folder()?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if let Err(error) =
        crate::FOLDERS.with(|slot| slot.get().unwrap().remember(dir.to_string_lossy().as_ref()))
    {
        s.invoke_act(ActionId::Notify, error.into());
        return None;
    }
    Some(dir.to_string_lossy().into_owned().into())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn folder(_s: &Session) -> Option<PathBuf> {
    None
}
