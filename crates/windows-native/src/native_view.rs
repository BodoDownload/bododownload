//! Project an engine snapshot into the same sections and labels as the desktop app.
//! Use the ID for commands. An index only identifies a row in the source snapshot.
use bododownload_engine::{Download, DownloadErrorCode, DownloadState as State};
use chrono::{DateTime, Local};
use url::{Position, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Downloading,
    NeedsYou,
    Paused,
    UpNext,
    RecentlyDone,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading",
            Self::NeedsYou => "Needs you",
            Self::Paused => "Paused",
            Self::UpNext => "Up next",
            Self::RecentlyDone => "Recently done",
        }
    }
}

pub fn section_of(state: State) -> Section {
    match state {
        State::Preparing | State::Downloading | State::Pausing | State::Finalizing => {
            Section::Downloading
        }
        State::Failed => Section::NeedsYou,
        State::Paused => Section::Paused,
        State::Queued => Section::UpNext,
        State::Completed | State::Canceled => Section::RecentlyDone,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Video,
    Disk,
    Data,
    Audio,
    Document,
    Archive,
    Image,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Disk => "Disk image",
            Self::Data => "Data",
            Self::Audio => "Audio",
            Self::Document => "Document",
            Self::Archive => "Archive",
            Self::Image => "Image",
            Self::Other => "Other",
        }
    }
}

pub fn kind_of(name: &str) -> Kind {
    let Some((base, ext)) = name.rsplit_once('.') else {
        return Kind::Other;
    };
    if base.is_empty() {
        return Kind::Other;
    }
    match ext.to_ascii_lowercase().as_str() {
        "mkv" | "mp4" | "mov" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "ts" => Kind::Video,
        "iso" | "dmg" | "img" | "vhd" | "vhdx" | "vmdk" | "qcow2" | "appimage" | "msi" | "exe"
        | "pkg" | "deb" | "rpm" | "apk" => Kind::Disk,
        "parquet" | "csv" | "json" | "jsonl" | "tsv" | "sqlite" | "db" | "safetensors" | "gguf"
        | "bin" | "h5" | "npy" => Kind::Data,
        "flac" | "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "aiff" => Kind::Audio,
        "pdf" | "doc" | "docx" | "epub" | "txt" | "md" | "rtf" | "odt" | "xls" | "xlsx" | "ppt"
        | "pptx" => Kind::Document,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" | "xz" | "bz2" => Kind::Archive,
        "jpg" | "jpeg" | "png" | "gif" | "heic" | "webp" | "avif" | "tif" | "tiff" | "raw"
        | "svg" | "psd" => Kind::Image,
        _ => Kind::Other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Pause,
    Resume,
    Retry,
    FreshLink,
    Reveal,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub index: usize,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub state: State,
    pub percent: Option<u8>,
    pub fill: bool,
    pub striped: bool,
    pub meta: String,
    pub speed: String,
    pub eta: String,
    pub action: Option<Action>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub section: Section,
    pub count: usize,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Copy)]
pub struct Totals {
    pub active: usize,
    /// Bytes already written for active transfers.
    pub active_bytes: u64,
    /// Sum of known file sizes for active transfers.
    pub active_total: u64,
    pub speed: u64,
    /// Remaining bytes include queued files with known sizes.
    pub left: u64,
    pub seconds: f64,
    pub unknown: bool,
}

#[derive(Debug, Clone)]
pub struct Hero {
    pub value: String,
    pub unit: &'static str,
    pub label: &'static str,
    pub clock: String,
}

#[derive(Debug, Clone)]
pub struct QueueView {
    pub count: usize,
    pub sections: Vec<Group>,
    pub totals: Totals,
    pub hero: Hero,
    pub completed_count: usize,
    pub can_pause_all: bool,
    pub can_resume_all: bool,
    pub show_all: bool,
}

/// Decimal units with the same rounding as the desktop English formatter.
pub fn units(bytes: u64) -> String {
    let (scale, unit) = match bytes {
        1_000_000_000_000.. => (1_000_000_000_000, "TB"),
        1_000_000_000.. => (1_000_000_000, "GB"),
        1_000_000.. => (1_000_000, "MB"),
        1_000.. => (1_000, "KB"),
        _ => return format!("{bytes} B"),
    };
    if bytes / scale < 100 {
        let tenths = (bytes + scale / 20) / (scale / 10);
        if !tenths.is_multiple_of(10) {
            return format!("{}.{} {unit}", tenths / 10, tenths % 10);
        }
        return format!("{} {unit}", tenths / 10);
    }
    let whole = bytes / scale + u64::from(bytes % scale >= scale / 2);
    let mut text = whole.to_string();
    for i in (1..text.len()).rev().skip(2).step_by(3) {
        text.insert(i, ',');
    }
    format!("{text} {unit}")
}

pub fn rate_label(speed: u64) -> String {
    format!("{}/s", units(speed))
}

pub fn progress(item: &Download) -> Option<u8> {
    if item.state == State::Completed {
        return Some(100);
    }
    let size = item.total_bytes.filter(|&n| n > 0)?;
    Some(((u128::from(item.bytes_written) * 100 / u128::from(size)).min(99)) as u8)
}

pub fn seconds_left(item: &Download) -> f64 {
    match item.total_bytes {
        Some(total) if total > 0 && item.speed_bps > 0 => {
            (total.saturating_sub(item.bytes_written) as f64 / item.speed_bps as f64).max(1.0)
        }
        _ => f64::INFINITY,
    }
}

pub fn time_left(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return String::new();
    }
    if seconds < 60.0 {
        return "under a minute".into();
    }
    if seconds < 3600.0 {
        return format!("{} min", (seconds / 60.0).ceil());
    }
    if seconds >= 36_000.0 {
        return format!("about {} h", (seconds / 3600.0).round());
    }
    let halves = (seconds / 1800.0).round() as u32;
    let fraction = if halves.is_multiple_of(2) { "" } else { "½" };
    format!("about {}{fraction} h", halves / 2)
}

pub fn big_time(seconds: f64) -> (String, &'static str) {
    if !seconds.is_finite() || seconds <= 0.0 {
        return (String::new(), "");
    }
    if seconds < 60.0 {
        return ("<1".into(), "min");
    }
    if seconds < 3600.0 {
        return ((seconds / 60.0).ceil().to_string(), "min");
    }
    let minutes = (seconds % 3600.0 / 60.0).round() as u32;
    (format!("{}:{minutes:02}", (seconds / 3600.0).floor()), "h")
}

fn local_time(ms: u64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(ms.try_into().ok()?).map(|time| time.with_timezone(&Local))
}

pub fn finish_clock(now_ms: u64, seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return String::new();
    }
    local_time(now_ms.saturating_add((seconds * 1000.0) as u64))
        .map(|time| time.format("%-I:%M %p").to_string())
        .unwrap_or_default()
}

pub fn finished_text(completed_ms: Option<u64>, now_ms: u64) -> String {
    let Some(at) = completed_ms.filter(|&ms| ms > 0).and_then(local_time) else {
        return "—".into();
    };
    let Some(now) = local_time(now_ms) else {
        return "—".into();
    };
    let days = (now.date_naive() - at.date_naive()).num_days();
    at.format(match days {
        ..=0 => "Today %I:%M %p",
        1 => "Yesterday %I:%M %p",
        2..=6 => "%a %I:%M %p",
        _ => "%b %-d",
    })
    .to_string()
}

pub fn source_host(url: &str) -> String {
    Url::parse(url)
        .map(|url| url[Position::BeforeHost..Position::AfterPort].to_string())
        .unwrap_or_default()
}

pub fn link_expired(item: &Download) -> bool {
    item.state == State::Failed
        && (item.error_code == Some(DownloadErrorCode::LinkRefreshRequired)
            || item.error.as_deref().is_some_and(|error| {
                error.split("HTTP ").skip(1).any(|rest| {
                    matches!(rest.get(..3), Some("401" | "403" | "404" | "410"))
                        && !rest
                            .as_bytes()
                            .get(3)
                            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                })
            }))
}

fn row(index: usize, item: &Download) -> Row {
    let percent = progress(item);
    let amount = || match item.total_bytes {
        Some(size) => format!("{} / {}", units(item.bytes_written), units(size)),
        None => units(item.bytes_written),
    };
    let (meta, action) = match item.state {
        State::Preparing => (
            format!("{} · checking the link…", source_host(&item.url)),
            Some(Action::Pause),
        ),
        State::Downloading => (amount(), Some(Action::Pause)),
        State::Pausing => ("Pausing…".into(), None),
        State::Finalizing => (format!("Finalizing… · {}", amount()), None),
        State::Paused => {
            let label = percent
                .map(|n| format!("{n}%"))
                .unwrap_or_else(|| "Paused".into());
            (format!("{label} · {}", amount()), Some(Action::Resume))
        }
        State::Failed if link_expired(item) => (
            "Link expired. Paste a fresh one.".into(),
            Some(Action::FreshLink),
        ),
        State::Failed => (
            item.error
                .clone()
                .unwrap_or_else(|| "The download stopped.".into()),
            Some(Action::Retry),
        ),
        State::Queued => {
            let size = item
                .total_bytes
                .map(units)
                .unwrap_or_else(|| "Size unknown".into());
            (
                format!("{size} · {}", source_host(&item.url)),
                Some(Action::Pause),
            )
        }
        State::Completed => (
            format!(
                "{} · {}",
                units(item.total_bytes.unwrap_or(item.bytes_written)),
                source_host(&item.url)
            ),
            Some(Action::Reveal),
        ),
        State::Canceled => (format!("Canceled · {}", source_host(&item.url)), None),
    };
    let stopped = matches!(item.state, State::Failed | State::Paused);
    let fill = percent.is_some() && (stopped || section_of(item.state) == Section::Downloading);
    let (speed, eta) = if item.state == State::Downloading && item.speed_bps > 0 {
        (rate_label(item.speed_bps), time_left(seconds_left(item)))
    } else {
        Default::default()
    };
    Row {
        index,
        id: item.id.clone(),
        name: item.file_name.clone(),
        kind: kind_of(&item.file_name),
        state: item.state,
        percent,
        fill,
        striped: fill && stopped,
        meta,
        speed,
        eta,
        action,
    }
}

/// Build the main screen without formatting the full completed history on every progress tick.
pub fn project(items: &[Download], now_ms: u64, queue_held: bool) -> QueueView {
    use Section::*;
    let mut groups = [Downloading, NeedsYou, Paused, UpNext, RecentlyDone].map(|section| Group {
        section,
        count: 0,
        rows: Vec::new(),
    });
    let mut totals = Totals {
        active: 0,
        active_bytes: 0,
        active_total: 0,
        speed: 0,
        left: 0,
        seconds: f64::INFINITY,
        unknown: false,
    };
    let mut completed_count = 0;
    let mut done = 0;
    let mut recent: Vec<usize> = Vec::with_capacity(3);
    for (index, item) in items.iter().enumerate() {
        let section = section_of(item.state);
        if section == RecentlyDone {
            done += 1;
            completed_count += usize::from(item.state == State::Completed);
            // Preserve queue order on ties, including canceled records without a timestamp.
            let key = item.completed_at_ms.unwrap_or_default();
            let at =
                recent.partition_point(|&i| items[i].completed_at_ms.unwrap_or_default() >= key);
            if at < 3 {
                recent.truncate(2);
                recent.insert(at, index);
            }
            continue;
        }
        if section == Downloading {
            totals.active += 1;
            totals.speed = totals.speed.saturating_add(item.speed_bps);
            totals.active_bytes = totals.active_bytes.saturating_add(item.bytes_written);
            totals.active_total = totals
                .active_total
                .saturating_add(item.total_bytes.unwrap_or_default());
        }
        if matches!(section, Downloading | UpNext) {
            totals.unknown |= item.total_bytes.is_none();
            totals.left = totals.left.saturating_add(
                item.total_bytes
                    .unwrap_or_default()
                    .saturating_sub(item.bytes_written),
            );
        }
        let group = &mut groups[section as usize];
        group.count += 1;
        group.rows.push(row(index, item));
    }
    let finished = &mut groups[RecentlyDone as usize];
    finished.count = completed_count;
    finished.rows = recent.into_iter().map(|i| row(i, &items[i])).collect();
    if totals.speed > 0 {
        totals.seconds = totals.left as f64 / totals.speed as f64;
    }

    let attention = groups[NeedsYou as usize].count > 0;
    let paused = groups[Paused as usize].count > 0;
    let queued = groups[UpNext as usize].count > 0;
    let can_pause_all = totals.active > 0 || queued;
    let hero = if totals.active > 0 && totals.seconds.is_finite() {
        let (value, unit) = big_time(totals.seconds);
        Hero {
            value,
            unit,
            label: "until everything is here",
            clock: finish_clock(now_ms, totals.seconds),
        }
    } else {
        let (value, label) = if totals.active > 0 {
            ("…", "starting")
        } else if attention {
            ("Needs you", "")
        } else if paused {
            ("Paused", "")
        } else if queued && queue_held {
            ("Held", "")
        } else if queued {
            ("Up next", "")
        } else if completed_count > 0 {
            ("All here", "")
        } else {
            ("Ready", "")
        };
        Hero {
            value: value.into(),
            unit: "",
            label,
            clock: String::new(),
        }
    };
    QueueView {
        count: items.len(),
        sections: groups
            .into_iter()
            .filter(|group| !group.rows.is_empty())
            .collect(),
        totals,
        hero,
        completed_count,
        can_pause_all,
        can_resume_all: !can_pause_all && (paused || attention),
        show_all: done > 3,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Kind,
    Size,
    From,
    #[default]
    Finished,
}

#[derive(Debug, Clone, Default)]
pub struct ReadyOptions {
    pub query: String,
    pub kinds: Vec<Kind>,
    pub sort: SortKey,
    pub ascending: bool,
}

impl ReadyOptions {
    pub fn sort_by(&mut self, key: SortKey) {
        self.ascending = if key == self.sort {
            !self.ascending
        } else {
            !matches!(key, SortKey::Size | SortKey::Finished)
        };
        self.sort = key;
    }

    pub fn toggle_kind(&mut self, kind: Kind) {
        if let Some(index) = self.kinds.iter().position(|&k| k == kind) {
            self.kinds.remove(index);
        } else {
            self.kinds.push(kind);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReadyRow {
    pub index: usize,
    pub id: String,
    pub name: String,
    pub directory: String,
    pub kind: Kind,
    pub bytes: u64,
    pub size: String,
    pub host: String,
    pub finished: String,
}

#[derive(Debug, Default, Clone)]
pub struct ReadyView {
    pub count: usize,
    pub total: u64,
    pub kinds: Vec<(Kind, usize)>,
    pub rows: Vec<ReadyRow>,
}

/// Totals and kind badges describe all finished files, even when the table is filtered.
pub fn ready(items: &[Download], now_ms: u64, options: &ReadyOptions) -> ReadyView {
    let mut view = ReadyView::default();
    let query = options.query.trim().to_lowercase();
    for (index, item) in items.iter().enumerate() {
        if item.state != State::Completed {
            continue;
        }
        let kind = kind_of(&item.file_name);
        let bytes = item.total_bytes.unwrap_or(item.bytes_written);
        view.count += 1;
        view.total = view.total.saturating_add(bytes);
        if let Some((_, count)) = view.kinds.iter_mut().find(|(key, _)| *key == kind) {
            *count += 1;
        } else {
            view.kinds.push((kind, 1));
        }
        if !options.kinds.is_empty() && !options.kinds.contains(&kind) {
            continue;
        }
        let host = source_host(&item.url);
        if !query.is_empty()
            && !item.file_name.to_lowercase().contains(&query)
            && !host.to_lowercase().contains(&query)
            && !item.directory.to_lowercase().contains(&query)
        {
            continue;
        }
        view.rows.push(ReadyRow {
            index,
            id: item.id.clone(),
            name: item.file_name.clone(),
            directory: item.directory.clone(),
            kind,
            bytes,
            size: units(bytes),
            host,
            finished: finished_text(item.completed_at_ms, now_ms),
        });
    }
    view.kinds
        .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    // The name key is computed once per row. Preserve source order for equivalent values.
    if options.sort == SortKey::Name {
        if options.ascending {
            view.rows.sort_by_cached_key(|row| row.name.to_lowercase());
        } else {
            view.rows
                .sort_by_cached_key(|row| std::cmp::Reverse(row.name.to_lowercase()));
        }
    } else {
        let timestamp = |row: &ReadyRow| items[row.index].completed_at_ms.unwrap_or_default();
        view.rows.sort_by(|a, b| {
            let order = match options.sort {
                SortKey::Name => unreachable!(),
                SortKey::Kind => a.kind.label().cmp(b.kind.label()),
                SortKey::Size => a.bytes.cmp(&b.bytes),
                SortKey::From => a.host.cmp(&b.host),
                SortKey::Finished => timestamp(a).cmp(&timestamp(b)),
            };
            if options.ascending {
                order
            } else {
                order.reverse()
            }
        });
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn file(id: &str, state: State) -> Download {
        Download {
            id: id.into(),
            url: "https://DOWNLOADS.example.org:8443/file?token=private".into(),
            file_name: format!("{id}.zip"),
            directory: r"C:\Downloads".into(),
            state,
            bytes_written: if state == State::Completed {
                100_000_000
            } else {
                25_000_000
            },
            total_bytes: Some(100_000_000),
            speed_bps: if state == State::Downloading {
                1_000_000
            } else {
                0
            },
            connections: 8,
            error: None,
            error_code: None,
            added_at_ms: Some(1),
            completed_at_ms: (state == State::Completed).then_some(1000),
            segments: Vec::new(),
        }
    }

    #[test]
    fn main_screen_preserves_engine_indices_and_sums_only_pending_bytes() {
        let mut items = [
            file("done", State::Completed),
            file("queued", State::Queued),
            file("failed", State::Failed),
            file("active", State::Downloading),
            file("paused", State::Paused),
            file("checking", State::Preparing),
        ];
        items[5].total_bytes = None;
        items[5].bytes_written = 0;
        let view = project(&items, 1_000, false);
        assert_eq!(view.count, 6);
        assert_eq!(view.completed_count, 1);
        let labels: Vec<_> = view.sections.iter().map(|g| g.section.label()).collect();
        assert_eq!(
            labels,
            [
                "Downloading",
                "Needs you",
                "Paused",
                "Up next",
                "Recently done"
            ]
        );
        let positions: Vec<_> = view
            .sections
            .iter()
            .flat_map(|group| &group.rows)
            .map(|r| {
                assert_eq!(r.id, items[r.index].id);
                r.index
            })
            .collect();
        assert_eq!(positions, [3, 5, 2, 4, 1, 0]);
        assert!(view.can_pause_all && !view.can_resume_all);
        assert_eq!(view.totals.active, 2);
        assert_eq!(view.totals.active_bytes, 25_000_000);
        assert_eq!(view.totals.active_total, 100_000_000);
        assert_eq!(view.totals.left, 150_000_000);
        assert!(view.totals.unknown);
        assert_eq!(view.totals.seconds, 150.0);
        assert_eq!((view.hero.value.as_str(), view.hero.unit), ("3", "min"));
        let active = &view.sections[0].rows[0];
        assert_eq!(active.meta, "25 MB / 100 MB");
        assert_eq!(active.speed, "1 MB/s");
        assert_eq!(active.eta, "2 min");
        assert_eq!(active.percent, Some(25));
        assert!(active.fill && !active.striped);
        assert_eq!(
            view.sections[0].rows[1].meta,
            "downloads.example.org:8443 · checking the link…"
        );
        assert!(view.sections[2].rows[0].striped);
        assert!(!view.sections[3].rows[0].fill);
    }

    #[test]
    fn hero_follows_desktop_priority_and_queue_hold_state() {
        let items = [
            file("starting", State::Preparing),
            file("failed", State::Failed),
            file("paused", State::Paused),
            file("queued", State::Queued),
            file("ok", State::Completed),
            file("removed", State::Canceled),
        ];
        for (start, expected) in [
            "…",
            "Needs you",
            "Paused",
            "Held",
            "All here",
            "Ready",
            "Ready",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(project(&items[start..], 0, true).hero.value, expected);
        }
        assert_eq!(project(&items[3..], 0, false).hero.value, "Up next");
        assert!(project(&items[1..3], 0, false).can_resume_all);
        assert!(!project(&items[1..4], 0, false).can_resume_all);
    }

    #[test]
    fn recent_is_limited_and_stable_but_ready_excludes_canceled_rows() {
        let mut items = vec![file("canceled", State::Canceled)];
        for timestamp in [500, 900, 700, 900, 100] {
            let mut item = file(&items.len().to_string(), State::Completed);
            item.completed_at_ms = Some(timestamp);
            items.push(item);
        }
        let view = project(&items, 1_000, false);
        let recent = &view.sections[0];
        assert!(view.show_all);
        assert_eq!(recent.count, 5);
        assert_eq!(
            recent.rows.iter().map(|r| r.index).collect::<Vec<_>>(),
            [2, 4, 3]
        );
        let finished = ready(&items, 1_000, &ReadyOptions::default());
        assert_eq!(
            finished.rows.iter().map(|r| r.index).collect::<Vec<_>>(),
            [2, 4, 3, 1, 5]
        );
        let mixed = project(&items[..2], 1_000, false);
        assert_eq!(mixed.sections[0].count, 1);
        assert_eq!(mixed.sections[0].rows[1].action, None);
    }

    #[test]
    fn unconfirmed_progress_stays_below_100_and_unknown_sizes_have_no_fill() {
        let mut item = file("pending", State::Finalizing);
        item.bytes_written = u64::MAX;
        item.total_bytes = Some(u64::MAX);
        assert_eq!(progress(&item), Some(99));
        assert_eq!(row(0, &item).action, None);
        for total in [Some(0), None] {
            item.total_bytes = total;
            assert_eq!(progress(&item), None);
            assert!(!row(0, &item).fill);
            assert!(seconds_left(&item).is_infinite());
        }
        item.state = State::Completed;
        assert_eq!(progress(&item), Some(100));
        assert_eq!(row(0, &item).action, Some(Action::Reveal));
    }

    #[test]
    fn failed_download_offers_retry_or_fresh_link_based_on_engine_error() {
        let mut item = file("broken", State::Failed);
        item.error = Some("The server returned HTTP 403.".into());
        assert_eq!(row(0, &item).action, Some(Action::FreshLink));
        assert_eq!(row(0, &item).meta, "Link expired. Paste a fresh one.");
        for error in ["HTTP 4030", "HTTP 404a", "HTTP 503", "Connection lost"] {
            item.error = Some(error.into());
            assert_eq!(row(0, &item).action, Some(Action::Retry));
            assert_eq!(row(0, &item).meta, error);
        }
        item.error_code = Some(DownloadErrorCode::LinkRefreshRequired);
        assert!(link_expired(&item));
        item.state = State::Paused;
        assert!(!link_expired(&item));
        assert_eq!(row(0, &item).action, Some(Action::Resume));
    }

    #[test]
    fn ready_filters_and_sorts_without_changing_totals_or_source_ids() {
        let mut items = [
            file("Zebra", State::Completed),
            file("apple", State::Completed),
            file("map", State::Completed),
        ];
        items[1].url = "https://a.test/other".into();
        items[2].file_name = "MAP.PnG".into();
        items[2].directory = r"D:\Albums".into();
        items[2].total_bytes = None;
        items[2].bytes_written = 250_000_000;
        let mut options = ReadyOptions::default();
        let order = |opts: &ReadyOptions| {
            ready(&items, 0, opts)
                .rows
                .into_iter()
                .map(|r| r.index)
                .collect::<Vec<_>>()
        };
        options.sort_by(SortKey::Name);
        assert_eq!(order(&options), [1, 2, 0]);
        options.sort_by(SortKey::Name);
        assert_eq!(order(&options), [0, 2, 1]);
        options.sort_by(SortKey::From);
        assert_eq!(order(&options), [1, 0, 2]);
        options.sort_by(SortKey::Kind);
        assert_eq!(order(&options), [0, 1, 2]);
        options.sort_by(SortKey::Size);
        assert_eq!(order(&options), [2, 0, 1]);
        options.query = "  ALBUMS  ".into();
        assert_eq!(order(&options), [2]);
        options.query = "A.TEST".into();
        assert_eq!(order(&options), [1]);
        options.query = "pNg".into();
        assert_eq!(order(&options), [2]);
        options.toggle_kind(Kind::Archive);
        assert!(order(&options).is_empty());
        options.toggle_kind(Kind::Image);
        let view = ready(&items, 0, &options);
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].id, "map");
        assert_eq!(view.rows[0].size, "250 MB");
        assert_eq!(view.total, 450_000_000);
        assert_eq!(view.count, 3);
        assert_eq!(view.kinds, [(Kind::Archive, 2), (Kind::Image, 1)]);
    }

    #[test]
    fn english_units_and_time_labels_follow_the_desktop_cutoffs() {
        for (bytes, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1 KB"),
            (1050, "1.1 KB"),
            (99_950, "100 KB"),
            (100_500, "101 KB"),
            (999_999, "1,000 KB"),
            (7_149_000_000, "7.1 GB"),
            (u64::MAX, "18,446,744 TB"),
        ] {
            assert_eq!(units(bytes), expected);
        }
        assert_eq!(time_left(59.9), "under a minute");
        assert_eq!(time_left(60.1), "2 min");
        assert_eq!(time_left(5400.0), "about 1½ h");
        assert_eq!(time_left(38_000.0), "about 11 h");
        assert_eq!(big_time(0.5), ("<1".into(), "min"));
        assert_eq!(big_time(5400.0), ("1:30".into(), "h"));
        assert_eq!(time_left(f64::INFINITY), "");
    }

    #[test]
    fn day_labels_use_local_dates_across_midnight() {
        let at = |day| {
            Local
                .with_ymd_and_hms(2026, 1, day, 15, 14, 0)
                .unwrap()
                .timestamp_millis() as u64
        };
        assert_eq!(finish_clock(at(10), 60.0), "3:15 PM");
        assert_eq!(finished_text(Some(at(10)), at(10)), "Today 03:14 PM");
        assert_eq!(finished_text(Some(at(9)), at(10)), "Yesterday 03:14 PM");
        assert_eq!(finished_text(Some(at(8)), at(10)), "Thu 03:14 PM");
        assert_eq!(finished_text(Some(at(3)), at(10)), "Jan 3");
        assert_eq!(finished_text(None, at(10)), "—");
    }
}
