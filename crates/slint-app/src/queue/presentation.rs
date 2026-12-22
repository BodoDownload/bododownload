//! Menu ordering, wording and shortcut hints. Action identity comes from
//! the same projection used by rows and Details.
use super::actions::{accepts, upcoming, Selection};
use crate::{ActionId, Command, Transfer, TransferStatus};

// Render the Mac key with the shared backspace icon, independent of font coverage.
const DELETE_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Backspace"
} else {
    "Del"
};

pub fn actions(
    item: &Transfer,
    rows: &[Transfer],
    phone: bool,
    mobile: bool,
    can_replace: bool,
) -> Vec<Command> {
    let Selection {
        count,
        pause,
        resume,
    } = Selection::from_rows(rows);
    let bulk = !phone && item.selected && count > 1;
    let mut list = Vec::new();
    let mut add = |key: ActionId, label: &str, shortcut: &str| {
        list.push(Command {
            key,
            target: if bulk { "".into() } else { item.id.clone() },
            label: label.into(),
            shortcut: shortcut.into(),
        })
    };
    if bulk {
        for (key, verb, n) in [
            (ActionId::PauseSelected, "Pause", pause),
            (ActionId::ResumeSelected, "Resume", resume),
        ] {
            if n > 0 {
                let noun = if n == 1 { "download" } else { "downloads" };
                add(key, &format!("{verb} {n} {noun}"), "");
            }
        }
        add(ActionId::Clear, "Clear selection", "Esc");
        add(
            ActionId::DeleteSelected,
            &format!("Remove {count} downloads…"),
            DELETE_SHORTCUT,
        );
        return list;
    }
    if phone {
        add(ActionId::Toggle, "Select", "");
    }
    let primary = upcoming(item.primary, item.status);
    match primary {
        ActionId::Pause => add(primary, "Pause", "Space"),
        ActionId::Fresh if phone && can_replace => add(primary, "Refresh link", ""),
        ActionId::Resume => add(primary, "Resume", "Space"),
        ActionId::Retry => add(primary, "Retry", ""),
        ActionId::Open => {
            add(primary, "Open", if mobile || phone { "" } else { "Enter" });
            if !phone {
                add(ActionId::Reveal, "Show in folder", "");
            }
        }
        _ => (),
    }
    if !phone {
        if can_replace && accepts(ActionId::Fresh, primary) {
            add(ActionId::Fresh, "Refresh link…", "");
        }
        if item.status == TransferStatus::Queued {
            let queued = rows.iter().filter(|r| r.status == TransferStatus::Queued);
            if queued.clone().any(|r| r.top < item.top) {
                add(ActionId::Front, "Start next", "");
            }
            if queued.clone().any(|r| r.top > item.top) {
                add(ActionId::Back, "Send to back", "");
            }
        }
    }
    add(ActionId::Copy, "Copy link", "");
    add(ActionId::Details, "Details", "");
    if !phone {
        add(
            ActionId::Toggle,
            if item.selected { "Deselect" } else { "Select" },
            "",
        );
    }
    add(
        ActionId::Delete,
        if phone { "Delete" } else { "Delete…" },
        DELETE_SHORTCUT,
    );
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_links_require_a_new_source_even_in_a_mixed_selection() {
        let expired = Transfer {
            state: "Failed".into(),
            selected: true,
            status: TransferStatus::Failed,
            primary: ActionId::Fresh,
            ..Default::default()
        };
        let paused = Transfer {
            state: "Paused".into(),
            status: TransferStatus::Paused,
            primary: ActionId::Resume,
            selected: true,
            ..Default::default()
        };
        let rows = [expired.clone(), paused];
        for phone in [false, true] {
            let menu = actions(&expired, &rows[..1], phone, phone, true);
            assert!(menu.iter().any(|action| action.key == ActionId::Fresh));
            assert!(!menu.iter().any(|action| action.key == ActionId::Resume));
        }
        assert_eq!(
            actions(&expired, &rows, false, false, true)[0].label,
            "Resume 1 download"
        );
    }

    #[test]
    fn a_menu_opened_while_pausing_lists_what_the_paused_download_accepts() {
        let row = |status, primary| Transfer {
            status,
            primary,
            ..Default::default()
        };
        let pausing = row(TransferStatus::Pausing, ActionId::None);
        let paused = row(TransferStatus::Paused, ActionId::Resume);
        for (phone, can_replace) in [(false, true), (false, false), (true, true)] {
            let keys = |row: &Transfer| -> Vec<_> {
                actions(row, std::slice::from_ref(row), phone, phone, can_replace)
                    .into_iter()
                    .map(|action| (action.key, action.label))
                    .collect()
            };
            assert_eq!(keys(&pausing), keys(&paused));
            assert!(keys(&pausing)
                .iter()
                .any(|(key, _)| *key == ActionId::Resume));
            assert_eq!(
                keys(&pausing)
                    .iter()
                    .any(|(_, label)| label == "Refresh link…"),
                can_replace && !phone
            );
        }
        // A row that is moving or being sent has no action to offer until that ends.
        let sending = row(TransferStatus::Paused, ActionId::None);
        let menu = actions(&sending, std::slice::from_ref(&sending), false, false, true);
        assert_eq!(menu[0].key, ActionId::Copy);
    }

    #[test]
    fn mixed_selection_counts_only_eligible_downloads() {
        let rows = [
            (TransferStatus::Downloading, ActionId::Pause),
            (TransferStatus::Paused, ActionId::Resume),
            (TransferStatus::Completed, ActionId::Open),
            (TransferStatus::Queued, ActionId::Pause),
        ]
        .map(|(status, primary)| Transfer {
            status,
            primary,
            selected: true,
            ..Default::default()
        });
        let menu = actions(&rows[0], &rows, false, false, false);
        assert_eq!(menu[0].label, "Pause 2 downloads");
        assert_eq!(menu[1].label, "Resume 1 download");
        assert_eq!(menu[3].label, "Remove 4 downloads…");
        assert!(matches!(menu[3].shortcut.as_str(), "Backspace" | "Del"));
        let single = actions(&rows[0], &rows[..1], false, false, false);
        assert_eq!(single.last().unwrap().shortcut, menu[3].shortcut);
        assert!(menu.iter().all(|a| a.shortcut != "Space"));
        let menu = actions(&rows[0], &rows[..2], false, false, false);
        assert_eq!(menu[0].label, "Pause 1 download");
        assert_eq!(menu[1].label, "Resume 1 download");
        assert!(actions(&rows[0], &rows, true, true, false)
            .iter()
            .any(|a| a.label == "Copy link"));
    }
}
