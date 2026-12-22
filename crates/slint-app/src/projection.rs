use crate::{queue::actions, ActionId, Filter, ProgressSegment, Section, Transfer, TransferGroup};
use bododownload_engine::{file_category, Download, DownloadState as State, Settings};
use chrono::{DateTime, Local};
use std::collections::{BTreeMap, HashSet};

/// Includes the optional digest field in the expanded browser window.
pub const EXPANDED_OFFER_HEIGHT: u32 = 730;

pub(crate) mod metrics {
    include!(concat!(env!("OUT_DIR"), "/list_metrics.rs"));
}

pub fn group(state: State) -> TransferGroup {
    match state {
        State::Failed => TransferGroup::Failed,
        State::Paused => TransferGroup::Paused,
        State::Queued => TransferGroup::Queued,
        State::Completed | State::Canceled => TransferGroup::Recent,
        State::Preparing | State::Downloading | State::Pausing | State::Finalizing => {
            TransferGroup::Active
        }
    }
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(base, ext)| {
            !base.is_empty()
                && (1..=5).contains(&ext.len())
                && ext.bytes().all(|c| c.is_ascii_alphanumeric())
        })
        .map_or("", |(_, ext)| ext)
}

pub(crate) use bododownload_engine::file_kind as kind;

/// Both windows and the preview use the engine's file names and category
/// mapping. Never derive a folder from a query string or an entire batch.
pub fn connect_folders(s: &crate::Session) {
    s.on_category_for(|name, url| {
        let url = url.trim();
        if url.contains(char::is_whitespace) {
            return "".into();
        }
        let name = name.trim();
        if !name.is_empty() {
            return bododownload_engine::file_folder(name).into();
        }
        bododownload_engine::suggested_filename(url)
            .map(|file| bododownload_engine::file_folder(&file).into())
            .unwrap_or_default()
    });
    s.on_directory_name(|path| {
        std::path::Path::new(path.as_str())
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path.as_str())
            .into()
    });
}

pub fn units(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1000. {
            break;
        }
        value /= 1000.;
        unit = next;
    }
    let digits = if value >= 100. { 1. } else { 10. };
    format!("{} {unit}", (value * digits).round() / digits)
}

fn rate(speed: u64) -> String {
    if speed == 0 {
        String::new()
    } else {
        format!("{}/s", units(speed))
    }
}

fn left(d: &Download) -> u64 {
    d.total_bytes
        .unwrap_or_default()
        .saturating_sub(d.bytes_written)
}

fn eta(seconds: f64) -> String {
    if seconds < 60. {
        "under a minute".into()
    } else if seconds < 3600. {
        format!("{} min", (seconds / 60.).ceil())
    } else {
        let step = if seconds < 36_000. { 2. } else { 1. };
        format!("about {} h", (seconds * step / 3600.).round() / step).replace(".5", "½")
    }
}

fn stamp(ms: Option<u64>, today: chrono::NaiveDate) -> String {
    let Some(time) = ms.and_then(|v| DateTime::from_timestamp_millis(v as i64)) else {
        return "—".into();
    };
    let here = time.with_timezone(&Local);
    let days = (today - here.date_naive()).num_days();
    here.format(match days {
        ..=0 => "Today %H:%M",
        1 => "Yesterday %H:%M",
        2..=6 => "%a %H:%M",
        _ => "%e %b",
    })
    .to_string()
}

fn host(d: &Download) -> String {
    url::Url::parse(&d.url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn transfer(d: &Download, selected: bool) -> Transfer {
    transfer_at(
        d,
        selected,
        Local::now().date_naive(),
        host(d),
        kind(&d.file_name),
    )
}

fn transfer_at(
    d: &Download,
    selected: bool,
    today: chrono::NaiveDate,
    host: String,
    kind: &str,
) -> Transfer {
    let tail_chars = d
        .file_name
        .rsplit_once('.')
        .map_or(8, |(_, ext)| (ext.chars().count() + 5).max(8));
    let cut = if d.file_name.chars().count() > tail_chars + 5 {
        d.file_name
            .char_indices()
            .rev()
            .nth(tail_chars - 1)
            .unwrap()
            .0
    } else {
        d.file_name.len()
    };
    let (title, tail) = d.file_name.split_at(cut);
    let percent = if d.state == State::Completed {
        100
    } else {
        d.total_bytes.filter(|n| *n > 0).map_or(-1, |n| {
            ((u128::from(d.bytes_written) * 100 / n as u128).min(99)) as i32
        })
    };
    let error = d.error.as_deref().unwrap_or("The download stopped.");
    let primary = actions::primary(d);
    let remaining = if d.speed_bps > 0 && d.total_bytes.is_some() {
        eta(left(d) as f64 / d.speed_bps as f64)
    } else {
        String::new()
    };
    let size = d.total_bytes.map(units).unwrap_or_else(|| {
        if d.state == State::Completed {
            units(d.bytes_written)
        } else {
            "Size unknown".into()
        }
    });
    let amount = if d.total_bytes.is_some() {
        format!("{} / {size}", units(d.bytes_written))
    } else {
        units(d.bytes_written)
    };
    let category = std::path::Path::new(&d.directory)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&d.directory);
    let location = if crate::platform::MOBILE {
        if category == "downloads" {
            "Private downloads".to_owned()
        } else {
            let root = if cfg!(target_os = "ios") {
                "Files"
            } else {
                "Downloads"
            };
            format!("{root} / BodoDownload / {category}")
        }
    } else {
        d.directory.clone()
    };
    Transfer {
        category: if crate::platform::MOBILE && category == "downloads" {
            "Private downloads"
        } else {
            category
        }
        .into(),
        location: location.into(),
        id: d.id.as_str().into(),
        title: title.into(),
        tail: tail.into(),
        extension: extension(&d.file_name).to_ascii_uppercase().into(),
        state: format!("{:?}", d.state).into(),
        group: group(d.state),
        status: d.state.into(),
        primary,
        error: if primary == ActionId::Fresh {
            "Link expired. Paste a fresh one."
        } else {
            error
        }
        .into(),
        percent,
        kind: kind.into(),
        has_bytes: d.bytes_written > 0,
        received: format!("{} received", amount.replace(" / ", " of ")).into(),
        request_mode: if d.segments.len() > 1 {
            "Parallel ranges"
        } else if d.bytes_written > 0 {
            "Single request"
        } else {
            "—"
        }
        .into(),
        amount: amount.into(),
        size: size.into(),
        short_remaining: remaining
            .replace("under a minute", "<1 min")
            .replace("about ", "~")
            .into(),
        remaining: remaining.into(),
        host: host.into(),
        rate: rate(d.speed_bps).into(),
        selected,
        folder: d.directory.as_str().into(),
        url: d.url.as_str().into(),
        connections: d.connections as i32,
        can_set_connections: actions::can_set_connections(d),
        finished: stamp(d.completed_at_ms, today).into(),
        ..Default::default()
    }
}

// Sample the midpoint of each of the 84 cells, matching src/lib/api/downloads.ts.
// Values are remaining (0), received (1) and writing (2).
pub fn coverage(d: &Download) -> Vec<i32> {
    let Some(n) = d.total_bytes.filter(|n| *n > 0) else {
        return vec![];
    };
    let width = n as f64 / 84.;
    (0..84)
        .map(|i| {
            let point = (i as f64 + 0.5) * width;
            if d.state == State::Completed {
                return 1;
            }
            if d.segments.is_empty() {
                return i32::from(point < d.bytes_written as f64);
            }
            let Some(part) = d
                .segments
                .iter()
                .find(|s| point >= s.start as f64 && point < s.end as f64)
            else {
                return 0;
            };
            let received = part.start.saturating_add(part.written) as f64;
            if point < received {
                1
            } else if d.state == State::Downloading && point < received + width {
                2
            } else {
                0
            }
        })
        .collect()
}

#[derive(Default)]
pub struct View {
    pub ready: bool,
    pub query: String,
    pub sort: String,
    pub descending: bool,
    pub folder: Option<String>,
    pub kinds: HashSet<String>,
    pub selected: HashSet<String>,
}

#[derive(Default)]
pub struct Page {
    pub rows: Vec<Transfer>,
    pub sections: Vec<Section>,
    pub bars: Vec<ProgressSegment>,
    pub filters: Vec<Filter>,
    pub height: f32,
    pub phone_height: f32,
    pub active: i32,
    pub complete: i32,
    pub ready_bytes: u64,
    pub headline: String,
    pub em: f32,
    pub unit: &'static str,
    pub clock: String,
    pub rate: String,
    pub left: String,
    pub unfinished_left: String,
    pub speed: u64,
    pub can_pause: bool,
    pub can_resume: bool,
}

pub fn project(items: &[Download], settings: Settings, view: &View) -> Page {
    let today = Local::now().date_naive();
    let mut page = Page::default();
    let mut recent_count = 0;
    let mut active = Vec::new();
    let mut failed = Vec::new();
    let mut paused = Vec::new();
    let mut queued = Vec::new();
    let mut recent: Vec<&Download> = Vec::new();
    let mut counts = BTreeMap::new();
    let (mut pending, mut unfinished) = (0u64, 0u64);
    for d in items {
        let section = group(d.state);
        let action = actions::primary(d);
        page.can_pause |= actions::accepts(ActionId::PauseAll, action);
        page.can_resume |= actions::accepts(ActionId::ResumePaused, action);
        match section {
            TransferGroup::Active => active.push(d),
            TransferGroup::Failed => failed.push(d),
            TransferGroup::Paused => paused.push(d),
            TransferGroup::Queued => queued.push(d),
            TransferGroup::Recent if view.ready => recent.push(d),
            TransferGroup::Recent => {
                // Only three entries appear under Recently done. Keep those three
                // in stable chronological order without sorting the whole history.
                recent_count += 1;
                let rank = recent.partition_point(|row| row.completed_at_ms >= d.completed_at_ms);
                if rank < 3 {
                    recent.insert(rank, d);
                    recent.truncate(3);
                }
            }
        }
        if section == TransferGroup::Active {
            page.speed = page.speed.saturating_add(d.speed_bps);
        }
        if matches!(section, TransferGroup::Active | TransferGroup::Queued) {
            pending = pending.saturating_add(left(d));
        }
        if section != TransferGroup::Recent {
            unfinished = unfinished.saturating_add(left(d));
            page.bars.push(ProgressSegment {
                id: d.id.as_str().into(),
                kind: kind(&d.file_name).into(),
                status: d.state.into(),
                weight: (d.total_bytes.unwrap_or_default() as f32 / 1e8).max(8.),
                fraction: d
                    .total_bytes
                    .filter(|n| *n > 0)
                    .map_or(0., |n| (d.bytes_written as f32 / n as f32).min(1.)),
            });
        }
        if d.state == State::Completed {
            page.complete += 1;
            page.ready_bytes = page
                .ready_bytes
                .saturating_add(d.total_bytes.unwrap_or(d.bytes_written));
        }
    }
    page.active = active.len() as i32;
    // Preserve the toolbar slot while pausing/finalizing. The command
    // still skips those transitional rows when resolving its targets.
    page.can_pause |= page.active > 0;
    page.rate = rate(page.speed);
    if pending > 0 || page.active > 0 {
        page.left = units(pending);
    }
    if unfinished > 0 {
        page.unfinished_left = units(unfinished);
    }
    let seconds = pending as f64 / page.speed as f64;
    let (title, em) = if page.active > 0 && seconds.is_finite() && seconds > 0.0 {
        if let Some(end) = Local::now()
            .checked_add_signed(chrono::Duration::seconds(seconds.min(31_536_000.) as i64))
        {
            page.clock = end.format("%H:%M").to_string();
        }
        page.unit = if seconds < 3600. { "min" } else { "h" };
        let number = if seconds < 60. {
            "<1".to_string()
        } else if seconds < 3600. {
            (seconds / 60.).ceil().to_string()
        } else {
            let minutes = (seconds / 60.).round() as u64;
            format!("{}:{:02}", minutes / 60, minutes % 60)
        };
        let em = number.len() as f32 * 0.6 + 0.85;
        (number, em)
    } else if page.active > 0 {
        ("…".into(), 1.)
    } else if !failed.is_empty() {
        ("Needs you".into(), 4.63)
    } else if !paused.is_empty() {
        ("Paused".into(), 3.28)
    } else if !queued.is_empty() && settings.queue_held {
        ("Held".into(), 2.03)
    } else if !queued.is_empty() {
        ("Up next".into(), 3.37)
    } else if page.complete > 0 {
        ("All here".into(), 3.28)
    } else {
        ("Ready".into(), 2.79)
    };
    page.headline = title;
    page.em = em;

    if view.ready {
        let needle = view.query.trim().to_lowercase();
        // Derive sort and search keys once per candidate. In particular, a
        // host sort must never reparse URLs in the comparison function.
        let mut done = recent
            .iter()
            .copied()
            .filter_map(|item| {
                if item.state != State::Completed
                    || view
                        .folder
                        .as_ref()
                        .is_some_and(|folder| *folder != item.directory)
                {
                    return None;
                }
                let category = file_category(&item.file_name);
                let filter = counts.entry(category.folder).or_insert_with(|| Filter {
                    category: category.folder.into(),
                    kind: category.filter_icon().into(),
                    count: 0,
                    selected: view.kinds.contains(category.folder),
                });
                filter.count += 1;
                if !view.kinds.is_empty() && !filter.selected {
                    return None;
                }
                let origin = host(item);
                let name = if view.sort == "Name" || !needle.is_empty() {
                    item.file_name.to_lowercase()
                } else {
                    String::new()
                };
                if !needle.is_empty()
                    && !name.contains(&needle)
                    && !category.folder.to_ascii_lowercase().contains(&needle)
                    && !item.directory.to_lowercase().contains(&needle)
                    && !origin.to_lowercase().contains(&needle)
                {
                    return None;
                }
                Some((item, category, origin, name))
            })
            .collect::<Vec<_>>();
        page.filters = counts.into_values().collect();
        page.filters.sort_by_key(|f| -f.count);
        done.sort_by(|(a, a_kind, a_host, a_name), (b, b_kind, b_host, b_name)| {
            let cmp = match view.sort.as_str() {
                "Name" => a_name.cmp(b_name),
                "Kind" => a_kind.folder.cmp(b_kind.folder),
                "Size" => a
                    .total_bytes
                    .unwrap_or(a.bytes_written)
                    .cmp(&b.total_bytes.unwrap_or(b.bytes_written)),
                "From" => a_host.cmp(b_host),
                _ => a.completed_at_ms.cmp(&b.completed_at_ms),
            };
            if view.descending {
                cmp.reverse()
            } else {
                cmp
            }
        });
        page.rows = done
            .into_iter()
            .enumerate()
            .map(|(index, (d, category, origin, _))| {
                let mut row = transfer_at(
                    d,
                    view.selected.contains(&d.id),
                    today,
                    origin,
                    category.kind,
                );
                row.top = index as f32 * metrics::FILE_ROW;
                row.phone_top = row.top;
                row
            })
            .collect();
        return page;
    }

    for (group, name, entries) in [
        (TransferGroup::Active, "Downloading", active),
        (TransferGroup::Failed, "Needs you", failed),
        (TransferGroup::Paused, "Paused", paused),
        (TransferGroup::Queued, "Up next", queued),
        (TransferGroup::Recent, "Recently done", recent),
    ] {
        if entries.is_empty() {
            continue;
        }
        let count = if group == TransferGroup::Recent {
            recent_count
        } else {
            entries.len()
        };
        if !page.sections.is_empty() {
            page.height += metrics::SECTION_GAP;
            page.phone_height += metrics::PHONE_SECTION_GAP;
        }
        page.sections.push(Section {
            group,
            name: name.into(),
            count: count as i32,
            selected: entries.iter().all(|d| view.selected.contains(&d.id)),
            top: page.height,
            phone_top: page.phone_height,
        });
        let header = metrics::HEADER_GAP
            + if matches!(group, TransferGroup::Active | TransferGroup::Queued) {
                metrics::ACTION
            } else {
                metrics::CHIP
            };
        page.height += header;
        page.phone_height += header;
        for (index, d) in entries.iter().enumerate() {
            let mut row = transfer_at(
                d,
                view.selected.contains(&d.id),
                today,
                host(d),
                kind(&d.file_name),
            );
            row.can_advance = d.state == State::Queued && index > 0;
            row.top = page.height;
            row.phone_top = page.phone_height;
            page.rows.push(row);
            page.height += metrics::TRANSFER + metrics::ROW_GAP;
            page.phone_height += metrics::PHONE_TRANSFER + metrics::ROW_GAP;
        }
        page.height -= metrics::ROW_GAP;
        page.phone_height -= metrics::ROW_GAP;
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_order_and_search_are_stable_with_equal_times_and_hosts() {
        let items = [
            (0, "b", "z"),
            (9, "a", "y"),
            (7, "b", "x"),
            (9, "a", "c"),
            (1, "c", "d"),
        ]
        .into_iter()
        .map(|(time, origin, id)| Download {
            id: id.into(),
            url: format!("https://{origin}.example/file"),
            file_name: format!("{id}.zip"),
            directory: "/files".into(),
            state: State::Completed,
            bytes_written: 128,
            total_bytes: Some(128),
            speed_bps: 0,
            connections: 0,
            error: None,
            error_code: None,
            added_at_ms: None,
            completed_at_ms: Some(time),
            segments: vec![],
        })
        .collect::<Vec<_>>();
        let ids = |page: &Page| {
            page.rows
                .iter()
                .map(|r| r.id.to_string())
                .collect::<Vec<_>>()
        };
        let recent = project(&items, Settings::default(), &View::default());
        assert_eq!(ids(&recent), ["y", "c", "x"]);
        assert_eq!(recent.sections[0].count, 5);
        let mut view = View {
            ready: true,
            sort: "From".to_owned(),
            ..View::default()
        };
        let sorted = project(&items, Settings::default(), &view);
        assert_eq!(ids(&sorted), ["y", "c", "z", "x", "d"]);
        assert_eq!(sorted.rows[4].top, 4. * metrics::FILE_ROW);
        view.query = "B.EXAMple".to_owned();
        view.sort = "Name".to_owned();
        assert_eq!(
            ids(&project(&items, Settings::default(), &view)),
            ["x", "z"]
        );
    }

    #[test]
    fn ready_uses_the_same_categories_but_keeps_icons_and_actual_locations() {
        let items = [
            "archive.7z.001",
            "data.json",
            "image.iso",
            "readme",
            "installer.MSI",
        ]
        .into_iter()
        .map(|name| Download {
            id: name.into(),
            url: "https://example.com/one".into(),
            file_name: name.into(),
            directory: "/files/Original".into(),
            state: State::Completed,
            bytes_written: 1,
            total_bytes: Some(1),
            speed_bps: 0,
            connections: 0,
            error: None,
            error_code: None,
            added_at_ms: None,
            completed_at_ms: Some(0),
            segments: vec![],
        })
        .collect::<Vec<_>>();
        let mut view = View {
            ready: true,
            ..View::default()
        };
        view.kinds.insert("General".into());
        let page = project(&items, Settings::default(), &view);
        assert_eq!(page.filters.len(), 3);
        assert_eq!(page.filters[0].category, "General");
        assert!(page.filters[0].selected);
        assert_eq!(page.filters[0].count, 3);
        assert_eq!(page.filters[0].kind, "Other");
        assert_eq!(
            page.rows
                .iter()
                .map(|r| r.kind.as_str())
                .collect::<Vec<_>>(),
            ["Data", "Disk image", "Other"]
        );
        assert!(page.rows.iter().all(|r| r.category == "Original"));
        view.kinds.clear();
        view.query = "compressed".into();
        let page = project(&items, Settings::default(), &view);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].id, "archive.7z.001");
    }

    #[test]
    fn queue_eta_carries_rounded_minutes_into_the_next_hour() {
        let item = Download {
            id: "1".into(),
            url: "https://example.invalid/file".into(),
            file_name: "file.zip".into(),
            directory: "/files".into(),
            state: State::Downloading,
            bytes_written: 0,
            total_bytes: Some(7199),
            speed_bps: 1,
            connections: 1,
            error: None,
            error_code: None,
            added_at_ms: None,
            completed_at_ms: None,
            segments: vec![],
        };
        assert_eq!(
            project(&[item], Settings::default(), &View::default()).headline,
            "2:00"
        );
    }

    #[test]
    fn tags_use_the_last_short_alphanumeric_extension() {
        for (file, tag) in [
            ("archive.7z", "7z"),
            ("part.7z.001", "001"),
            ("setup.ExE", "ExE"),
            (".env", ""),
            ("no extension", ""),
            ("file.", ""),
            ("file.a b", ""),
            ("file.safetensors", ""),
        ] {
            assert_eq!(extension(file), tag);
        }
    }
}
