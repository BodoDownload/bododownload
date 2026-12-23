//! Native power and network readings. The schedule worker calls the reader off the UI thread.
use bododownload_engine::Conditions;

pub(crate) fn reader() -> impl Fn() -> Conditions + Send + Sync + 'static {
    #[cfg(target_os = "android")]
    {
        let get = crate::android::condition_reader();
        move || decode(get())
    }
    #[cfg(not(target_os = "android"))]
    sample
}

/// A reading with the local time that download hours use.
pub(crate) fn observe(read: impl Fn() -> Conditions) -> Conditions {
    use chrono::Timelike;
    Conditions {
        minute: (chrono::Local::now().num_seconds_from_midnight() / 60) as u16,
        ..read()
    }
}

#[cfg(any(target_vendor = "apple", target_os = "android", test))]
pub(crate) fn decode(bits: i32) -> Conditions {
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

#[cfg(test)]
mod tests {
    use super::*;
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
