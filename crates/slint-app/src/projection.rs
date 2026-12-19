use crate::{Filter, ProgressSegment, Section, Transfer};
use bododownload_engine::{Download, DownloadErrorCode, DownloadState as State, Settings};
use chrono::{DateTime, Local};
use std::collections::{BTreeMap, HashSet};

pub const GROUPS: [&str; 5] = [
    "Downloading",
    "Needs you",
    "Paused",
    "Up next",
    "Recently done",
];

pub fn group(state: State) -> usize {
    match state {
        State::Failed => 1,
        State::Paused => 2,
        State::Queued => 3,
        State::Completed | State::Canceled => 4,
        _ => 0,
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

fn stamp(ms: Option<u64>) -> String {
    let Some(time) = ms.and_then(|v| DateTime::from_timestamp_millis(v as i64)) else {
        return "—".into();
    };
    let here = time.with_timezone(&Local);
    let days = (Local::now().date_naive() - here.date_naive()).num_days();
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
    let expired = d.state == State::Failed
        && (d.error_code == Some(DownloadErrorCode::LinkRefreshRequired)
            || ["401", "403", "404", "410"]
                .iter()
                .any(|code| error.contains(&format!("HTTP {code}"))));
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
        group: GROUPS[group(d.state)].into(),
        expired,
        error: if expired {
            "Link expired. Paste a fresh one."
        } else {
            error
        }
        .into(),
        percent,
        kind: kind(&d.file_name).into(),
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
        host: host(d).into(),
        rate: rate(d.speed_bps).into(),
        selected,
        folder: d.directory.as_str().into(),
        url: d.url.as_str().into(),
        connections: d.connections as i32,
        finished: stamp(d.completed_at_ms).into(),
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
    let mut page = Page::default();
    let mut groups: [Vec<&Download>; 5] = Default::default();
    let mut counts = BTreeMap::<&str, i32>::new();
    let (mut pending, mut unfinished) = (0u64, 0u64);
    for d in items {
        let index = group(d.state);
        groups[index].push(d);
        if index == 0 {
            page.speed = page.speed.saturating_add(d.speed_bps);
        }
        if index == 0 || index == 3 {
            pending = pending.saturating_add(left(d));
        }
        if index != 4 {
            unfinished = unfinished.saturating_add(left(d));
            page.bars.push(ProgressSegment {
                id: d.id.as_str().into(),
                kind: kind(&d.file_name).into(),
                state: format!("{:?}", d.state).into(),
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
            *counts.entry(kind(&d.file_name)).or_default() += 1;
        }
    }
    page.active = groups[0].len() as i32;
    page.can_pause = page.active > 0 || !groups[3].is_empty();
    page.can_resume = !groups[2].is_empty();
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
            format!(
                "{}:{:02}",
                (seconds / 3600.).floor(),
                (seconds % 3600. / 60.).round()
            )
        };
        let em = number.len() as f32 * 0.6 + 0.85;
        (number, em)
    } else if page.active > 0 {
        ("…".into(), 1.)
    } else if !groups[1].is_empty() {
        ("Needs you".into(), 4.63)
    } else if !groups[2].is_empty() {
        ("Paused".into(), 3.28)
    } else if !groups[3].is_empty() && settings.queue_held {
        ("Held".into(), 2.03)
    } else if !groups[3].is_empty() {
        ("Up next".into(), 3.37)
    } else if page.complete > 0 {
        ("All here".into(), 3.28)
    } else {
        ("Ready".into(), 2.79)
    };
    page.headline = title;
    page.em = em;

    if view.ready {
        page.filters = counts
            .into_iter()
            .map(|(kind, count)| Filter {
                kind: kind.into(),
                count,
                selected: view.kinds.contains(kind),
            })
            .collect();
        page.filters.sort_by_key(|f| -f.count);
        let needle = view.query.trim().to_lowercase();
        let done = &mut groups[4];
        done.retain(|d| {
            d.state == State::Completed
                && view
                    .folder
                    .as_ref()
                    .is_none_or(|folder| folder == &d.directory)
                && (view.kinds.is_empty() || view.kinds.contains(kind(&d.file_name)))
                && (needle.is_empty()
                    || [&d.file_name, &d.directory, &host(d)]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&needle)))
        });
        done.sort_by(|a, b| {
            let cmp = match view.sort.as_str() {
                "Name" => a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()),
                "Kind" => kind(&a.file_name).cmp(kind(&b.file_name)),
                "Size" => a
                    .total_bytes
                    .unwrap_or(a.bytes_written)
                    .cmp(&b.total_bytes.unwrap_or(b.bytes_written)),
                "From" => host(a).cmp(&host(b)),
                _ => a.completed_at_ms.cmp(&b.completed_at_ms),
            };
            if view.descending {
                cmp.reverse()
            } else {
                cmp
            }
        });
        page.rows = done
            .iter()
            .map(|d| transfer(d, view.selected.contains(&d.id)))
            .collect();
        return page;
    }

    groups[4].sort_by_key(|d| std::cmp::Reverse(d.completed_at_ms));
    for (i, entries) in groups.iter().enumerate().filter(|(_, g)| !g.is_empty()) {
        let count = entries.len();
        let visible = if i == 4 { count.min(3) } else { count };
        if !page.sections.is_empty() {
            page.height += 28.;
            page.phone_height += 22.;
        }
        page.sections.push(Section {
            name: GROUPS[i].into(),
            count: count as i32,
            selected: entries[..visible]
                .iter()
                .all(|d| view.selected.contains(&d.id)),
            top: page.height,
            phone_top: page.phone_height,
        });
        let header = if i == 0 || i == 3 { 46. } else { 38. };
        page.height += header;
        page.phone_height += header;
        for (index, d) in entries[..visible].iter().enumerate() {
            let mut row = transfer(d, view.selected.contains(&d.id));
            row.can_advance = d.state == State::Queued && index > 0;
            row.top = page.height;
            row.phone_top = page.phone_height;
            page.rows.push(row);
            page.height += 80.;
            page.phone_height += 74.;
        }
        page.height -= 8.;
        page.phone_height -= 8.;
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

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
