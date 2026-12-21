//! Download hours editor and the bridge between live observations and the engine.
use crate::{App, Session};
use bododownload_engine::{Engine, TransferPolicy};
use chrono::Timelike;
use slint::ComponentHandle;
use std::time::Duration;
use tokio::sync::watch;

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

pub(crate) fn show_policy(s: &Session, p: TransferPolicy) {
    let time = |v: Option<u16>| {
        v.map(|n| format!("{:02}:{:02}", n / 60, n % 60))
            .unwrap_or_default()
    };
    s.set_hours_start(time(p.start_minute).into());
    s.set_hours_end(time(p.end_minute).into());
    s.set_wifi_only(p.wifi_only);
    s.set_plugged(p.charging_only);
}

pub(crate) fn connect_editor(s: &Session, commit: impl Fn(TransferPolicy) + 'static) {
    s.on_valid_hours(|a, b| bounds(&a, &b).is_some());
    s.on_schedule(move |start, end, wifi_only, charging_only| {
        if let Some((start_minute, end_minute)) = bounds(&start, &end) {
            commit(TransferPolicy {
                start_minute,
                end_minute,
                wifi_only,
                charging_only,
            });
        }
    });
}

// A cloned receiver retains the version consumed by the worker. Comparing
// values alone loses a newer edit that happens to repeat the failed value.
fn restore_failed_save(
    s: &Session,
    attempted: &watch::Receiver<TransferPolicy>,
    saved: TransferPolicy,
) {
    if matches!(attempted.has_changed(), Ok(false)) {
        show_policy(s, saved);
        s.invoke_act(
            crate::ActionId::Notify,
            "Could not save the download schedule.".into(),
        );
    }
}

pub fn connect(app: &App, engine: Engine, native: bool) {
    let s = app.global::<Session>();
    show_policy(&s, engine.transfer_policy());
    let weak = app.as_weak();
    let (lifetime, mut changes) = watch::channel(engine.transfer_policy());
    // Session owns the sender. Dropping a window cancels its sampler even when
    // the platform process survives and subsequently creates another window.
    let ui = weak.clone();
    connect_editor(&s, move |policy| {
        if let Some(app) = ui.upgrade() {
            show_policy(&app.global::<Session>(), policy);
        }
        let _ = lifetime.send(policy);
    });
    let refresh = |app: App| {
        app.global::<Session>()
            .invoke_act(crate::ActionId::Refresh, "".into())
    };
    let mut recovered = engine.recovery_notifications();
    let read = std::sync::Arc::new(crate::conditions::reader());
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
                                .invoke_act(crate::ActionId::Notify, err.to_string().into())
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
                        let attempted = changes.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            restore_failed_save(&app.global::<Session>(), &attempted, current);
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
    fn late_save_failure_cannot_roll_back_a_newer_edit() {
        i_slint_backend_testing::init_no_event_loop();
        let window = App::new().unwrap();
        let session = window.global::<Session>();
        let first = TransferPolicy {
            wifi_only: true,
            ..TransferPolicy::default()
        };
        let saved = TransferPolicy::default();
        let (sender, mut changes) = watch::channel(saved);
        sender.send(first).unwrap();
        show_policy(&session, *changes.borrow_and_update());
        let attempted = changes.clone();
        let newer = TransferPolicy {
            charging_only: true,
            ..first
        };
        sender.send(newer).unwrap();
        show_policy(&session, newer);
        restore_failed_save(&session, &attempted, saved);
        assert!(session.get_plugged());
        sender.send(first).unwrap();
        show_policy(&session, *changes.borrow_and_update());
        restore_failed_save(&session, &attempted, saved);
        assert!(session.get_wifi_only());
        restore_failed_save(&session, &changes, saved);
        assert!(!session.get_wifi_only());
    }
}
