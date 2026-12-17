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
        if selected.iter().any(|r| can_pause(r)) {
            add(
                "pause-selected",
                &format!("Pause {count} downloads"),
                "Space",
            );
        }
        if selected
            .iter()
            .any(|r| matches!(r.state.as_str(), "Paused" | "Failed"))
        {
            add(
                "resume-selected",
                &format!("Resume {count} downloads"),
                "Space",
            );
        }
        add("clear", "Clear selection", "Esc");
        add("delete", &format!("Delete {count} downloads…"), "⌫");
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
        add(
            "reveal",
            match (mobile, phone) {
                (true, true) => "Save",
                (true, false) => "Save to Files…",
                (false, true) => "Folder",
                (false, false) => "Show in folder",
            },
            "",
        );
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
    add("copy", if phone { "Link" } else { "Copy link" }, "");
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
