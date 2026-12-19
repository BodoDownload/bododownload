use crate::{Command, Transfer};

pub fn actions(item: &Transfer, rows: &[Transfer], phone: bool, mobile: bool) -> Vec<Command> {
    let mut list = Vec::new();
    let mut add = |key: &str, label: &str, shortcut: &str| {
        list.push(Command {
            key: key.into(),
            label: label.into(),
            shortcut: shortcut.into(),
        })
    };
    let selected: Vec<_> = rows.iter().filter(|r| r.selected).collect();
    let count = selected.len();
    let can_pause =
        |row: &Transfer| matches!(row.state.as_str(), "Downloading" | "Queued" | "Preparing");
    if !phone && item.selected && count > 1 {
        let pause = selected.iter().filter(|r| can_pause(r)).count();
        let resume = selected
            .iter()
            .filter(|r| matches!(r.state.as_str(), "Paused" | "Failed"))
            .count();
        for (key, verb, n) in [
            ("pause-selected", "Pause", pause),
            ("resume-selected", "Resume", resume),
        ] {
            if n > 0 {
                let noun = if n == 1 { "download" } else { "downloads" };
                add(key, &format!("{verb} {n} {noun}"), "");
            }
        }
        add("clear", "Clear selection", "Esc");
        add("delete", &format!("Remove {count} downloads…"), "⌫");
        return list;
    }
    if phone {
        add("toggle", "Select", "");
    }
    if can_pause(item) {
        add("pause", "Pause", "Space");
    } else if phone && item.expired {
        add("fresh", "Fresh link", "");
    } else if item.state == "Paused" {
        add("resume", "Resume", "Space");
    } else if item.state == "Failed" {
        add("resume", "Retry", "");
    } else if item.state == "Completed" {
        add("open", "Open", if mobile || phone { "" } else { "Enter" });
        if !phone {
            add("reveal", "Show in folder", "");
        }
    }
    if !phone {
        if matches!(item.state.as_str(), "Paused" | "Failed") {
            add("fresh", "Use a fresh link…", "");
        }
        if item.state == "Queued" {
            let queued = rows.iter().filter(|r| r.state == "Queued");
            if queued.clone().any(|r| r.top < item.top) {
                add("front", "Start next", "");
            }
            if queued.clone().any(|r| r.top > item.top) {
                add("back", "Send to back", "");
            }
        }
    }
    add("copy", "Copy link", "");
    add("details", "Details", "");
    if !phone {
        add(
            "toggle",
            if item.selected { "Deselect" } else { "Select" },
            "",
        );
    }
    add("delete", if phone { "Delete" } else { "Delete…" }, "⌫");
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_selection_counts_only_eligible_downloads() {
        let rows = ["Downloading", "Paused", "Completed", "Queued"].map(|state| Transfer {
            state: state.into(),
            selected: true,
            ..Default::default()
        });
        let menu = actions(&rows[0], &rows, false, false);
        assert_eq!(menu[0].label, "Pause 2 downloads");
        assert_eq!(menu[1].label, "Resume 1 download");
        assert_eq!(menu[3].label, "Remove 4 downloads…");
        assert!(menu.iter().all(|a| a.shortcut != "Space"));
        let menu = actions(&rows[0], &rows[..2], false, false);
        assert_eq!(menu[0].label, "Pause 1 download");
        assert_eq!(menu[1].label, "Resume 1 download");
        assert!(actions(&rows[0], &rows, true, true)
            .iter()
            .any(|a| a.label == "Copy link"));
    }
}
