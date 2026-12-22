//! Queue policy shared by presentation, selection counts and execution.
//! Labels and the host platform never determine a transfer's state.
use crate::{ActionId, Transfer, TransferStatus};
use bododownload_engine::{Download, DownloadErrorCode, DownloadState as State};
use std::collections::HashSet;

impl From<State> for TransferStatus {
    fn from(state: State) -> Self {
        match state {
            State::Queued => Self::Queued,
            State::Preparing => Self::Preparing,
            State::Downloading => Self::Downloading,
            State::Pausing => Self::Pausing,
            State::Paused => Self::Paused,
            State::Finalizing => Self::Finalizing,
            State::Completed => Self::Completed,
            State::Failed => Self::Failed,
            State::Canceled => Self::Canceled,
        }
    }
}

/// A completed file opens from its name or Details. Its row button reveals it.
pub(crate) fn primary(download: &Download) -> ActionId {
    match download.state {
        State::Queued | State::Preparing | State::Downloading => ActionId::Pause,
        State::Paused => ActionId::Resume,
        State::Failed if download.error_code == Some(DownloadErrorCode::LinkRefreshRequired) => {
            ActionId::Fresh
        }
        State::Failed => ActionId::Retry,
        State::Completed => ActionId::Open,
        State::Pausing | State::Finalizing | State::Canceled => ActionId::None,
    }
}

/// A menu outlives a pause that is still saving its progress. Offer what the row accepts next,
/// so the menu never opens without Resume.
pub(crate) fn upcoming(primary: ActionId, status: TransferStatus) -> ActionId {
    if status == TransferStatus::Pausing {
        ActionId::Resume
    } else {
        primary
    }
}

pub(crate) fn can_refresh(download: &Download) -> bool {
    let next = upcoming(primary(download), download.state.into());
    accepts(ActionId::Fresh, next)
}

pub(crate) fn pausable(download: &Download) -> bool {
    primary(download) == ActionId::Pause
}

pub(crate) fn can_relocate(activity: bododownload_engine::TransferActivity) -> bool {
    !crate::platform::MOBILE && activity.can_relocate
}

pub(crate) fn can_set_connections(download: &Download) -> bool {
    !matches!(
        download.state,
        State::Completed | State::Canceled | State::Finalizing
    )
}

/// Resume all only restarts intentional pauses. Retrying a failure requires
/// an explicit selection. A stale single-file command must still match.
pub(crate) fn accepts(request: ActionId, available: ActionId) -> bool {
    match request {
        ActionId::PauseAll | ActionId::PauseSelected => available == ActionId::Pause,
        ActionId::ResumePaused => available == ActionId::Resume,
        ActionId::ResumeSelected => matches!(available, ActionId::Resume | ActionId::Retry),
        ActionId::Fresh => matches!(
            available,
            ActionId::Resume | ActionId::Retry | ActionId::Fresh
        ),
        ActionId::Reveal | ActionId::DragFile => available == ActionId::Open,
        ActionId::None => false,
        _ => request == available,
    }
}

/// Dragging an unselected file leaves an existing selection alone. For a
/// selected source, export only completed members of the filtered list.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn drag_targets(
    source: &str,
    rows: impl Iterator<Item = Transfer>,
    selected: &HashSet<String>,
    pending: &HashSet<String>,
) -> Vec<String> {
    let group = selected.contains(source);
    let mut ids = Vec::new();
    let mut found = false;
    for row in rows {
        let id = row.id.as_str();
        if pending.contains(id) || !accepts(ActionId::DragFile, row.primary) {
            continue;
        }
        if id == source || (group && selected.contains(id)) {
            found |= id == source;
            ids.push(id.to_owned());
            if !group {
                break;
            }
        }
    }
    if !found {
        ids.clear();
    }
    ids
}

#[derive(Default)]
pub(super) struct Selection {
    pub count: usize,
    pub pause: usize,
    pub resume: usize,
}

impl Selection {
    pub fn from_rows(rows: &[Transfer]) -> Self {
        let mut selected = Self::default();
        for row in rows.iter().filter(|row| row.selected) {
            selected.count += 1;
            selected.pause += usize::from(accepts(ActionId::PauseSelected, row.primary));
            selected.resume += usize::from(accepts(ActionId::ResumeSelected, row.primary));
        }
        selected
    }
}

/// Resolve against a fresh snapshot at invocation. The order matters because
/// the queue index of a resumed download follows the user's selection order
/// in the engine list, independent of hash iteration or the menu's age.
pub(super) fn targets<'a>(
    request: ActionId,
    items: &'a [Download],
    selected: &'a HashSet<String>,
    pending: &'a HashSet<String>,
) -> impl Iterator<Item = (ActionId, &'a str)> {
    let all = matches!(request, ActionId::PauseAll | ActionId::ResumePaused);
    let candidates = items
        .iter()
        .filter(move |d| !pending.contains(&d.id) && (all || selected.contains(&d.id)));
    let request = match request {
        ActionId::ToggleBulk if candidates.clone().any(pausable) => ActionId::PauseSelected,
        ActionId::ToggleBulk => ActionId::ResumeSelected,
        other => other,
    };
    candidates.filter_map(move |d| {
        let action = primary(d);
        accepts(request, action).then_some((action, d.id.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands, projection};

    fn transfer(id: &str, state: State) -> Download {
        Download {
            id: id.into(),
            state,
            file_name: "file.zip".into(),
            directory: "/files".into(),
            url: "https://example.invalid/download".into(),
            bytes_written: 0,
            total_bytes: None,
            speed_bps: 0,
            connections: 1,
            error: None,
            error_code: None,
            added_at_ms: None,
            completed_at_ms: None,
            segments: vec![],
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn file_drag_requires_a_completed_source_and_skips_unfinished_and_hidden_files() {
        let selected = HashSet::from([
            "first".into(),
            "paused".into(),
            "removed".into(),
            "last".into(),
            "hidden".into(),
        ]);
        let pending = HashSet::from(["removed".into()]);
        let rows = [
            transfer("first", State::Completed),
            transfer("paused", State::Paused),
            transfer("removed", State::Completed),
            transfer("other", State::Completed),
            transfer("last", State::Completed),
        ];
        let drag = |id| {
            drag_targets(
                id,
                rows.iter().map(|d| projection::transfer(d, false)),
                &selected,
                &pending,
            )
        };
        assert_eq!(drag("first"), ["first", "last"]);
        assert_eq!(drag("last"), ["first", "last"]);
        assert_eq!(drag("other"), ["other"]);
        for id in ["hidden", "removed", "paused", "unknown"] {
            assert!(drag(id).is_empty());
        }
    }

    #[test]
    fn selection_bar_menu_and_dispatch_agree_on_mixed_queue() {
        let mut items = [
            transfer("paused", State::Paused),
            transfer("retryable", State::Failed),
            transfer("expired", State::Failed),
            transfer("done", State::Completed),
            transfer("removed", State::Paused),
            transfer("running", State::Downloading),
            transfer("queued", State::Queued),
        ];
        items[2].error_code = Some(DownloadErrorCode::LinkRefreshRequired);
        let selected: HashSet<_> = items.iter().take(6).map(|d| d.id.clone()).collect();
        let pending = HashSet::from(["removed".to_owned()]);
        let rows: Vec<_> = items
            .iter()
            .filter(|d| !pending.contains(&d.id))
            .map(|d| projection::transfer(d, selected.contains(&d.id)))
            .collect();
        let counts = Selection::from_rows(&rows);
        assert_eq!((counts.count, counts.pause, counts.resume), (5, 1, 2));
        let menu = commands::actions(&rows[0], &rows, false, false, true);
        assert_eq!(menu[0].label, "Pause 1 download");
        assert_eq!(menu[1].label, "Resume 2 downloads");
        assert_eq!(menu[3].label, "Remove 5 downloads…");
        let plan = |cmd| targets(cmd, &items, &selected, &pending).collect::<Vec<_>>();
        assert_eq!(plan(menu[0].key), [(ActionId::Pause, "running")]);
        assert_eq!(
            plan(menu[1].key),
            [(ActionId::Resume, "paused"), (ActionId::Retry, "retryable")]
        );
        assert_eq!(plan(ActionId::ToggleBulk), plan(menu[0].key));
        assert_eq!(
            plan(ActionId::PauseAll),
            [(ActionId::Pause, "running"), (ActionId::Pause, "queued")]
        );
        assert_eq!(plan(ActionId::ResumePaused), [(ActionId::Resume, "paused")]);
        // The action was displayed before the first and sixth items finished.
        items[0].state = State::Completed;
        items[5].state = State::Completed;
        for cmd in [menu[1].key, ActionId::ToggleBulk] {
            assert_eq!(
                targets(cmd, &items, &selected, &pending).collect::<Vec<_>>(),
                [(ActionId::Retry, "retryable")]
            );
        }
        assert!(!accepts(ActionId::Resume, primary(&items[0])));
        assert!(!accepts(ActionId::Retry, primary(&items[2])));
    }

    #[test]
    fn row_details_and_menu_keep_the_action_when_labels_change() {
        for (state, expired, expected) in [
            (State::Preparing, false, ActionId::Pause),
            (State::Paused, false, ActionId::Resume),
            (State::Failed, false, ActionId::Retry),
            (State::Failed, true, ActionId::Fresh),
            (State::Completed, false, ActionId::Open),
        ] {
            let mut d = transfer("one", state);
            d.error_code = expired.then_some(DownloadErrorCode::LinkRefreshRequired);
            let mut row = projection::transfer(&d, false);
            assert_eq!(row.primary, expected);
            row.state = "Translated state".into();
            for phone in [false, true] {
                let mut menu =
                    commands::actions(&row, std::slice::from_ref(&row), phone, phone, true);
                let action = &mut menu[usize::from(phone)];
                action.label = "Translated action".into();
                assert_eq!(action.key, row.primary);
                assert!(accepts(action.key, primary(&d)));
                assert_eq!(
                    menu.iter().any(|a| a.key == ActionId::Reveal),
                    !phone && state == State::Completed
                );
            }
        }
    }
}
