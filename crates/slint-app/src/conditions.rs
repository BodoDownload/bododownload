//! Observe the actual default route, external power and local wall clock.
//! Sampling on a worker keeps filesystem and platform calls off the UI thread.
use crate::{App, Session};
use bododownload_engine::{Conditions, Engine, FolderRule, MatchBy, TransferPolicy};
use chrono::Timelike;
use slint::ComponentHandle;
use std::time::Duration;

#[cfg(any(target_vendor = "apple", target_os = "android", test))]
fn decode(bits: i32) -> Conditions {
    let flag = |offset: u32| match (bits >> offset) & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    };
    Conditions {
        online: flag(0),
        wifi: flag(2),
        charging: flag(4),
        ..Default::default()
    }
}

#[cfg(target_vendor = "apple")]
fn sample() -> Conditions {
    extern "C" {
        fn bodo_transfer_conditions() -> i32;
    }
    decode(unsafe { bodo_transfer_conditions() })
}

#[cfg(windows)]
fn sample() -> Conditions {
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::{GetBestInterface, GetIfEntry, IF_TYPE_IEEE80211, MIB_IFROW},
        System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
    };
    // Route lookup only. No packet is sent and the machine may be offline.
    unsafe {
        let mut power: SYSTEM_POWER_STATUS = std::mem::zeroed();
        let charging = (GetSystemPowerStatus(&mut power) != 0 && power.ACLineStatus <= 1)
            .then_some(power.ACLineStatus == 1);
        let mut row: MIB_IFROW = std::mem::zeroed();
        let route = GetBestInterface(u32::from_ne_bytes([192, 0, 2, 1]), &mut row.dwIndex);
        let wifi =
            (route == 0 && GetIfEntry(&mut row) == 0).then_some(row.dwType == IF_TYPE_IEEE80211);
        // An absent IPv4 route needn't mean no connectivity (IPv6-only networks).
        Conditions {
            online: (route == 0).then_some(true),
            wifi,
            charging,
            ..Default::default()
        }
    }
}

#[cfg(target_os = "linux")]
fn sample() -> Conditions {
    use std::{fs, path::Path};
    let wifi = fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|routes| {
            routes
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let interface = fields.next()?;
                    if fields.next()? != "00000000" {
                        return None;
                    }
                    let metric = fields.nth(4)?.parse::<u32>().ok()?;
                    Some((metric, interface))
                })
                .min()
                .map(|(_, interface)| {
                    let dev = Path::new("/sys/class/net").join(interface);
                    dev.join("wireless").exists() || dev.join("phy80211").exists()
                })
        });
    let charging = fs::read_dir("/sys/class/power_supply")
        .ok()
        .and_then(|devices| {
            devices
                .flatten()
                .filter_map(|device| {
                    let v = fs::read_to_string(device.path().join("online")).ok()?;
                    match v.trim() {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    }
                })
                .reduce(|a, b| a || b)
        });
    Conditions {
        online: wifi.map(|_| true),
        wifi,
        charging,
        ..Default::default()
    }
}

#[cfg(not(any(
    target_vendor = "apple",
    windows,
    target_os = "android",
    target_os = "linux"
)))]
fn sample() -> Conditions {
    Conditions::default()
}

fn bounds(start: &str, end: &str) -> Option<(Option<u16>, Option<u16>)> {
    if start.is_empty() && end.is_empty() {
        return Some((None, None));
    }
    let time = |v: &str| {
        let (h, m) = if v.len() == 4 && v.is_ascii() {
            v.split_at(2)
        } else {
            v.split_once(':')?
        };
        if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let h = h.parse::<u16>().ok()?;
        let m = m.parse::<u16>().ok()?;
        (h < 24 && m < 60).then_some(h * 60 + m)
    };
    let (a, b) = (time(start)?, time(end)?);
    (a != b).then_some((Some(a), Some(b)))
}

fn show_policy(s: &Session, p: TransferPolicy) {
    let time = |v: Option<u16>| {
        v.map(|n| format!("{:02}:{:02}", n / 60, n % 60))
            .unwrap_or_default()
    };
    s.set_hours_start(time(p.start_minute).into());
    s.set_hours_end(time(p.end_minute).into());
    s.set_wifi_only(p.wifi_only);
    s.set_plugged(p.charging_only);
}

fn show_rules(s: &Session, rules: Vec<FolderRule>) {
    let rows = rules
        .into_iter()
        .map(|r| crate::Rule {
            kind: match r.by {
                MatchBy::Website => 0,
                MatchBy::Extension => 1,
                MatchBy::FileName => 2,
            },
            pattern: r.pattern.into(),
            folder: r.folder.into(),
        })
        .collect::<Vec<_>>();
    s.set_rules(std::rc::Rc::new(slint::VecModel::from(rows)).into());
}

pub fn connect(app: &App, engine: Engine, native: bool) {
    let s = app.global::<Session>();
    show_policy(&s, engine.transfer_policy());
    show_rules(&s, engine.folder_rules());
    s.on_valid_hours(|a, b| bounds(&a, &b).is_some());
    let worker = engine.clone();
    let ui = app.as_weak();
    s.on_save_rule(move |kind, pattern, folder, remove| {
        let Some(app) = ui.upgrade() else {
            return;
        };
        let s = app.global::<Session>();
        if s.get_editing_rule() {
            return;
        }
        s.set_editing_rule(true);
        s.set_rule_error("".into());
        let engine = worker.clone();
        let ui = ui.clone();
        tokio::task::spawn_blocking(move || {
            let mut rules = engine.folder_rules();
            if remove >= 0 {
                if (remove as usize) < rules.len() {
                    rules.remove(remove as usize);
                }
            } else {
                rules.push(FolderRule {
                    by: match kind {
                        1 => MatchBy::Extension,
                        2 => MatchBy::FileName,
                        _ => MatchBy::Website,
                    },
                    pattern: pattern.into(),
                    folder: folder.into(),
                });
            }
            let result = engine.set_folder_rules(rules);
            let current = engine.folder_rules();
            let _ = ui.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                s.set_editing_rule(false);
                match result {
                    Ok(()) => show_rules(&s, current),
                    Err(e) => s.set_rule_error(e.to_string().into()),
                }
            });
        });
    });
    #[cfg(target_os = "android")]
    let sample = {
        let get = crate::android::condition_reader();
        move || decode(get())
    };
    let weak = app.as_weak();
    let (lifetime, mut changes) = tokio::sync::watch::channel(engine.transfer_policy());
    // Session owns the sender. Dropping a window cancels its sampler even when
    // the platform process survives and subsequently creates another window.
    let ui = weak.clone();
    s.on_schedule(move |start, end, wifi_only, charging_only| {
        let Some((start_minute, end_minute)) = bounds(&start, &end) else {
            return;
        };
        let policy = TransferPolicy {
            start_minute,
            end_minute,
            wifi_only,
            charging_only,
        };
        if let Some(app) = ui.upgrade() {
            show_policy(&app.global::<Session>(), policy);
        }
        let _ = lifetime.send(policy);
    });
    let refresh = |app: App| {
        app.global::<Session>()
            .invoke_act("refresh".into(), "".into())
    };
    let mut recovered = engine.recovery_notifications();
    let read = std::sync::Arc::new(sample);
    tokio::spawn(async move {
        let mut last = None;
        loop {
            if native {
                let reader = read.clone();
                let Ok(mut observation) = tokio::task::spawn_blocking(move || reader()).await
                else {
                    break;
                };
                observation.minute = (chrono::Local::now().num_seconds_from_midnight() / 60) as u16;
                if changes.has_changed().is_err() {
                    break;
                }
                if last != Some(observation) {
                    let result = engine.set_conditions(observation).and_then(|_| {
                        if last.is_none() {
                            engine.start_queued()
                        } else {
                            Ok(())
                        }
                    });
                    if let Err(err) = result {
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            app.global::<Session>()
                                .invoke_act("error".into(), err.to_string().into())
                        });
                        break;
                    }
                    last = Some(observation);
                    if weak.upgrade_in_event_loop(refresh).is_err() {
                        break;
                    }
                }
            }
            tokio::select! {
                retry = recovered.changed() => {
                    if retry.is_err() || weak.upgrade_in_event_loop(refresh).is_err() {
                        break;
                    }
                }
                changed = changes.changed() => {
                    if changed.is_err() { break; }
                    let policy = *changes.borrow_and_update();
                    let worker = engine.clone();
                    let result = tokio::task::spawn_blocking(move || worker.set_transfer_policy(policy)).await;
                    if matches!(result, Ok(Ok(()))) {
                        let _ = weak.upgrade_in_event_loop(refresh);
                    } else {
                        let current = engine.transfer_policy();
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            let s = app.global::<Session>();
                            show_policy(&s, current);
                            s.invoke_act("error".into(), "Could not save the download schedule.".into());
                        });
                    }
                },
                _ = tokio::time::sleep(Duration::from_secs(3)), if native => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_accepts_overnight_and_rejects_incomplete_times() {
        assert_eq!(bounds("22:00", "07:00"), Some((Some(1320), Some(420))));
        assert_eq!(bounds("1900", "0700"), Some((Some(1140), Some(420))));
        assert_eq!(bounds("", ""), Some((None, None)));
        for a in ["24:00", "11:60", "2:", "12:", "00:00", "+1:00", ""] {
            assert!(bounds(a, "00:00").is_none());
        }
    }
    #[test]
    fn unknown_readings_are_not_permission_to_download() {
        assert_eq!(decode(0), Conditions::default());
        let state = decode(2 | 1 << 2 | 2 << 4);
        assert_eq!(
            (state.online, state.wifi, state.charging),
            (Some(true), Some(false), Some(true))
        );
    }
}
