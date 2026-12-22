//! Choose the address other devices on the local network can reach. The default
//! route alone can lead into a VPN or a cellular connection.
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

struct Interface {
    ip: Ipv4Addr,
    /// Connected and shared with other devices. VPN and cellular links are not.
    shared: bool,
    /// Usually added by software, such as a container or a virtual machine.
    internal: bool,
}

/// Prefer the route, then the address already in use, so nothing rebinds without
/// a reason. A self-assigned address only counts if there is no other. An internal
/// interface only counts if it carries the network itself.
fn choose(
    interfaces: &[Interface],
    route: Option<Ipv4Addr>,
    current: Option<Ipv4Addr>,
) -> Option<Ipv4Addr> {
    let usable = |internal: bool| {
        interfaces
            .iter()
            .filter(move |i| i.shared && i.internal == internal && is_local(&i.ip))
            .map(|i| i.ip)
    };
    let known = |internal: bool| {
        [route, current]
            .into_iter()
            .flatten()
            .find(|ip| usable(internal).any(|other| other == *ip))
    };
    known(false)
        .filter(|ip| !ip.is_link_local())
        .or_else(|| usable(false).find(|ip| !ip.is_link_local()))
        .or_else(|| known(false))
        .or_else(|| usable(false).next())
        .or_else(|| known(true))
}

fn is_local(ip: &Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

pub(super) fn local(current: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let interfaces = interfaces();
    if interfaces.is_empty() {
        // The system did not list them. The route is still right on most networks.
        return route().filter(is_local);
    }
    choose(&interfaces, route(), current)
}

/// Ask which address the system would send from. No packet leaves this device.
fn route() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.255.254:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

#[cfg(unix)]
fn interfaces() -> Vec<Interface> {
    let mut found = Vec::new();
    let mut list = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut next: *const libc::ifaddrs = list;
    // The entries, names and addresses stay valid until freeifaddrs.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        // Android can leave the flags empty. Such an entry says nothing.
        if entry.ifa_addr.is_null() || entry.ifa_flags == 0 {
            continue;
        }
        if i32::from(unsafe { (*entry.ifa_addr).sa_family }) != libc::AF_INET {
            continue;
        }
        let address = unsafe { entry.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned() };
        let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) }.to_string_lossy();
        let has = |flag: libc::c_int| entry.ifa_flags & flag as libc::c_uint != 0;
        found.push(Interface {
            ip: Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()),
            shared: has(libc::IFF_UP)
                && has(libc::IFF_RUNNING)
                && has(libc::IFF_BROADCAST)
                && !has(libc::IFF_LOOPBACK)
                && !has(libc::IFF_POINTOPOINT)
                && !has(libc::IFF_NOARP),
            internal: is_internal(&name),
        });
    }
    unsafe { libc::freeifaddrs(list) };
    found
}

/// Linux lists a device for hardware only. macOS names real adapters en0, en1…
#[cfg(unix)]
fn is_internal(name: &str) -> bool {
    if cfg!(target_os = "linux") {
        !std::path::Path::new("/sys/class/net")
            .join(name)
            .join("device")
            .exists()
    } else {
        cfg!(target_os = "macos") && !name.starts_with("en")
    }
}

#[cfg(windows)]
fn interfaces() -> Vec<Interface> {
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
                GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD,
                IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
    };
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut found = Vec::new();
    let mut size = 16 * 1024_u32;
    // The list can grow between two calls.
    for _ in 0..3 {
        // The entries need the alignment of u64.
        let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
        let list = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let status = unsafe {
            GetAdaptersAddresses(AF_INET.into(), flags, std::ptr::null(), list, &mut size)
        };
        if status == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        let mut next = if status == ERROR_SUCCESS {
            list.cast_const()
        } else {
            std::ptr::null()
        };
        // The entries point into the buffer, which outlives both loops.
        while let Some(adapter) = unsafe { next.as_ref() } {
            next = adapter.Next;
            let mut unicast = adapter.FirstUnicastAddress.cast_const();
            while let Some(entry) = unsafe { unicast.as_ref() } {
                unicast = entry.Next;
                let address = entry.Address.lpSockaddr.cast::<SOCKADDR_IN>();
                if address.is_null() {
                    continue;
                }
                let address = unsafe { address.read_unaligned() };
                if address.sin_family != AF_INET {
                    continue;
                }
                let bytes = unsafe { address.sin_addr.S_un.S_addr }.to_ne_bytes();
                found.push(Interface {
                    ip: Ipv4Addr::from(bytes),
                    shared: adapter.OperStatus == IfOperStatusUp
                        && matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211),
                    internal: adapter.FirstGatewayAddress.is_null(),
                });
            }
        }
        break;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAN: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);
    const VPN: Ipv4Addr = Ipv4Addr::new(10, 8, 0, 2);

    fn adapter(ip: Ipv4Addr) -> Interface {
        Interface {
            ip,
            shared: true,
            internal: false,
        }
    }

    fn tunnel(ip: Ipv4Addr) -> Interface {
        Interface {
            shared: false,
            ..adapter(ip)
        }
    }

    fn virtual_adapter(ip: Ipv4Addr) -> Interface {
        Interface {
            internal: true,
            ..adapter(ip)
        }
    }

    #[test]
    fn a_vpn_or_cellular_route_keeps_the_local_network() {
        let found = [tunnel(VPN), adapter(LAN)];
        assert_eq!(choose(&found, Some(VPN), Some(LAN)), Some(LAN));
        assert_eq!(choose(&found, Some(VPN), None), Some(LAN));
        let shared = Ipv4Addr::new(100, 64, 0, 5);
        let found = [tunnel(shared), adapter(LAN)];
        assert_eq!(choose(&found, Some(shared), Some(LAN)), Some(LAN));
        assert_eq!(choose(&found, None, None), Some(LAN));
        // With only the VPN left there is nobody to receive from.
        assert_eq!(choose(&[tunnel(VPN)], Some(VPN), Some(LAN)), None);
        assert_eq!(
            choose(&[adapter(Ipv4Addr::new(8, 8, 8, 8))], None, None),
            None
        );
    }

    #[test]
    fn a_self_assigned_address_gives_way_to_the_network() {
        let cable = Ipv4Addr::new(169, 254, 1, 2);
        let found = [adapter(cable), tunnel(VPN), adapter(LAN)];
        assert_eq!(choose(&found, Some(VPN), Some(cable)), Some(LAN));
        assert_eq!(choose(&[adapter(cable)], None, None), Some(cable));
    }

    #[test]
    fn the_route_decides_between_two_adapters() {
        let ethernet = Ipv4Addr::new(192, 168, 1, 21);
        let found = [adapter(LAN), adapter(ethernet)];
        assert_eq!(choose(&found, Some(ethernet), Some(LAN)), Some(ethernet));
        // Without a usable route the address in use must not flap.
        assert_eq!(choose(&found, Some(VPN), Some(ethernet)), Some(ethernet));
        let unassigned = Ipv4Addr::new(169, 254, 7, 7);
        let found = [adapter(unassigned), adapter(LAN)];
        assert_eq!(choose(&found, None, None), Some(LAN));
        assert_eq!(choose(&found[..1], None, None), Some(unassigned));
    }

    #[test]
    fn virtual_adapters_only_count_when_they_carry_the_network() {
        let docker = Ipv4Addr::new(172, 17, 0, 1);
        let found = [virtual_adapter(docker), tunnel(VPN), adapter(LAN)];
        assert_eq!(choose(&found, Some(VPN), None), Some(LAN));
        assert_eq!(choose(&found, Some(docker), Some(docker)), Some(LAN));
        assert_eq!(choose(&found[..2], Some(VPN), None), None);
        // A bridge can hold the address of the real adapter behind it.
        let found = [virtual_adapter(LAN), virtual_adapter(docker), tunnel(VPN)];
        assert_eq!(choose(&found, Some(LAN), None), Some(LAN));
        assert_eq!(choose(&found, Some(VPN), Some(LAN)), Some(LAN));
    }

    #[test]
    fn the_system_lists_loopback_but_never_offers_it() {
        let found = interfaces();
        assert!(found.iter().any(|i| i.ip.is_loopback()));
        assert!(!found.iter().any(|i| i.ip.is_loopback() && i.shared));
    }
}
