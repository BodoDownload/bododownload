use crate::{schedule, ActionId, Gallery, Session, Transfer, TransferGroup, TransferStatus};
use slint::ComponentHandle;

/// Run production controls against in-memory settings without opening a queue.
pub fn create_gallery() -> Result<Gallery, slint::PlatformError> {
    let gallery = Gallery::new()?;
    let session = gallery.global::<Session>();
    session.set_sample(true);
    session.set_limit(3);
    session.set_streams(session.get_connections());
    session.set_preview_name("Field recordings.zip".into());
    session.set_detail(Transfer {
        id: "sample".into(),
        state: "Completed".into(),
        status: TransferStatus::Completed,
        group: TransferGroup::Recent,
        primary: ActionId::Open,
        title: "Field guide".into(),
        tail: ".pdf".into(),
        extension: "PDF".into(),
        category: "Documents".into(),
        kind: "Document".into(),
        size: "8 MB".into(),
        ..Default::default()
    });
    let weak = gallery.as_weak();
    schedule::connect_editor(&session, move |policy| {
        if let Some(gallery) = weak.upgrade() {
            schedule::show_policy(&gallery.global::<Session>(), policy);
        }
    });
    let weak = gallery.as_weak();
    session.on_act(move |key, value| {
        if let Some(gallery) = weak.upgrade() {
            let session = gallery.global::<Session>();
            match key {
                ActionId::Menu => {
                    session.invoke_announce("More actions for Field guide.pdf".into(), false)
                }
                ActionId::Reveal => {
                    session.invoke_announce("Show in folder · Documents".into(), false)
                }
                ActionId::FocusFile => session.set_focused_file(value),
                ActionId::Open => session.invoke_announce("Open Field guide.pdf".into(), false),
                ActionId::Toggle => {
                    let mut item = session.get_detail();
                    item.selected = !item.selected;
                    session.set_detail(item);
                }
                ActionId::Limit => session.set_limit(value.parse().unwrap_or(session.get_limit())),
                ActionId::Speed => {
                    session.set_speed_limit(value.parse().unwrap_or(session.get_speed_limit()))
                }
                _ => (),
            }
        }
    });
    Ok(gallery)
}
