//! Why a device can't be reached, in plain words, and what to do about it.

use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};

use serde::Serialize;

use super::session::Failure;
use super::wire::Refusal;

/// A reason a device can't be reached. Each has its own words and fix.
// Spec: tandem.SYN-24
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// The computer keeps the app off the local network.
    Blocked,
    /// Sync isn't listening here.
    NotListening,
    /// Nothing answers at the device's addresses.
    NotAnswering,
    /// The device is on another network, or a VPN is in the way.
    OtherNetwork,
    /// The device answers, but the app isn't running on it.
    NotRunning,
    /// No address is known for the device.
    NoAddress,
    /// The device no longer counts this one as of its collection.
    NotOfCollection,
    /// The two run different versions of the app.
    OtherVersion,
    /// The pairing code was used or has expired.
    CodeUsed,
    /// The device that answered isn't the one that showed the code.
    WrongDevice,
    /// The connection broke off.
    Broken,
}

/// A reason, said once, beside the way to fix it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Explained {
    pub reason: Reason,
    pub says: &'static str,
    pub fix: &'static str,
    /// The fix is a setting of the computer's, which the app can open.
    pub opens_settings: bool,
}

// Spec: tandem.SYN-24, tandem.SYN-29
pub fn explain(reason: Reason) -> Explained {
    let (says, fix, opens_settings) = match reason {
        Reason::Blocked if cfg!(target_os = "android") => (
            "This phone is keeping Wallstreet off the local network.",
            "Allow Wallstreet to find and connect to nearby devices: Settings → Apps → Wallstreet → Permissions → Nearby devices. Then try again.",
            false,
        ),
        Reason::Blocked => (
            "This computer is keeping Wallstreet off the local network.",
            "Allow Wallstreet under System Settings → Privacy & Security → Local Network, then try again.",
            true,
        ),
        Reason::NotListening => (
            "Sync isn't listening on this device, so the others can't reach it.",
            "Quit and reopen Wallstreet. If it stays so, another app may be holding the port.",
            false,
        ),
        Reason::NotAnswering => (
            "The device doesn't answer: it may be asleep, switched off or out of range of the network.",
            "Wake the device, open Wallstreet on it, and try again.",
            false,
        ),
        Reason::OtherNetwork => (
            "The device is on another network than this one, or a VPN is in the way.",
            "Put both devices on the same Wi-Fi, turn off any VPN, and try again.",
            false,
        ),
        Reason::NotRunning => ("The device answers, but Wallstreet isn't running on it.", "Open Wallstreet on the device.", false),
        Reason::NoAddress => (
            "This device hasn't found it on the network yet.",
            "Open Wallstreet on both devices, on the same network, and try again.",
            false,
        ),
        Reason::NotOfCollection => (
            "The device doesn't count this one as one of its own.",
            "Pair the two again with a pairing code.",
            false,
        ),
        Reason::OtherVersion => ("The two devices run different versions of Wallstreet.", "Update Wallstreet on both.", false),
        Reason::CodeUsed => ("The pairing code was used already or has expired.", "Show a new pairing code.", false),
        Reason::WrongDevice => (
            "Another device answered at the code's address than the one that showed it.",
            "Scan the code again, from the device showing it.",
            false,
        ),
        Reason::Broken => ("The connection broke off.", "Try again.", false),
    };
    Explained { reason, says, fix, opens_settings }
}

/// The reason behind a conversation that failed.
pub fn of_failure(f: &Failure) -> Reason {
    match f {
        Failure::Refused(Refusal::NotMember) | Failure::NotMember => Reason::NotOfCollection,
        Failure::Refused(Refusal::Schema) => Reason::OtherVersion,
        Failure::Refused(Refusal::BadCode) => Reason::CodeUsed,
        Failure::WrongDevice => Reason::WrongDevice,
        Failure::Restored | Failure::Broken(_) => Reason::Broken,
    }
}

/// An address of this device on a network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAddress {
    pub interface: String,
    pub ip: IpAddr,
    pub prefix: u8,
}

/// This device's addresses on its networks (not loopback).
// Spec: tandem.SYN-23
pub fn local_addresses() -> Vec<LocalAddress> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| {
            let (ip, prefix) = match &i.addr {
                if_addrs::IfAddr::V4(a) => (IpAddr::V4(a.ip), a.prefixlen),
                if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), a.prefixlen),
            };
            LocalAddress { interface: i.name, ip, prefix }
        })
        .collect()
}

fn same_network(a: IpAddr, b: IpAddr, prefix: u8) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix.min(32))) };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - u32::from(prefix.min(128))) };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

fn link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_link_local(),
        IpAddr::V6(a) => (a.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// Whether `ip` is on one of this device's networks.
pub fn on_our_networks(ip: IpAddr, locals: &[LocalAddress]) -> bool {
    (link_local(ip) && locals.iter().any(|l| l.ip.is_ipv4() == ip.is_ipv4()))
        || locals.iter().any(|l| same_network(l.ip, ip, l.prefix))
}

/// Whether a VPN's tunnel is up.
pub fn vpn_up(locals: &[LocalAddress]) -> bool {
    locals.iter().any(|l| {
        let n = l.interface.to_ascii_lowercase();
        ["utun", "tun", "tap", "wg", "ppp", "ipsec"].iter().any(|p| n.starts_with(p)) && !link_local(l.ip)
    })
}

/// Whether the computer keeps the app off the local network. Asked by sending
/// to the mDNS multicast group: no device being asleep or gone makes that fail,
/// so only a block does.
// Spec: tandem.SYN-27
pub fn local_network_blocked() -> bool {
    if !cfg!(any(target_os = "macos", target_os = "android")) {
        return false;
    }
    let has_lan = local_addresses().iter().any(|l| l.ip.is_ipv4() && !link_local(l.ip));
    if !has_lan {
        return false;
    }
    let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") else { return false };
    match sock.send_to(b"", "224.0.0.251:5353") {
        Ok(_) => false,
        Err(e) => matches!(e.kind(), ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable | ErrorKind::PermissionDenied),
    }
}

/// Why connecting to every address of a device failed.
// Spec: tandem.SYN-24, tandem.SYN-27
pub fn of_connect(errors: &[(SocketAddr, ErrorKind)], blocked: bool, locals: &[LocalAddress]) -> Reason {
    if errors.is_empty() {
        return Reason::NoAddress;
    }
    // Only a refusal that a block alone would make says the computer blocks;
    // `blocked` was asked separately, by something no other device affects.
    if blocked {
        return Reason::Blocked;
    }
    if errors.iter().any(|(_, k)| *k == ErrorKind::ConnectionRefused) {
        return Reason::NotRunning;
    }
    if !errors.iter().any(|(a, _)| on_our_networks(a.ip(), locals)) || vpn_up(locals) {
        return Reason::OtherNetwork;
    }
    Reason::NotAnswering
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan() -> Vec<LocalAddress> {
        vec![LocalAddress { interface: "en0".into(), ip: "192.168.1.10".parse().unwrap(), prefix: 24 }]
    }

    // Spec: tandem.SYN-24, tandem.SYN-27
    #[test]
    fn the_reasons_are_told_apart() {
        let here: SocketAddr = "192.168.1.20:47391".parse().unwrap();
        let away: SocketAddr = "10.0.0.5:47391".parse().unwrap();
        assert_eq!(of_connect(&[(here, ErrorKind::ConnectionRefused)], false, &lan()), Reason::NotRunning);
        assert_eq!(of_connect(&[(here, ErrorKind::TimedOut)], false, &lan()), Reason::NotAnswering);
        // A host that doesn't answer ARP looks like a block, but isn't one unless
        // the multicast probe says so.
        assert_eq!(of_connect(&[(here, ErrorKind::HostUnreachable)], false, &lan()), Reason::NotAnswering);
        assert_eq!(of_connect(&[(here, ErrorKind::HostUnreachable)], true, &lan()), Reason::Blocked);
        assert_eq!(of_connect(&[(away, ErrorKind::TimedOut)], false, &lan()), Reason::OtherNetwork);
        let mut vpn = lan();
        vpn.push(LocalAddress { interface: "utun4".into(), ip: "10.8.0.2".parse().unwrap(), prefix: 24 });
        assert_eq!(of_connect(&[(here, ErrorKind::TimedOut)], false, &vpn), Reason::OtherNetwork);
        assert_eq!(of_connect(&[], false, &lan()), Reason::NoAddress);
    }

    // Spec: tandem.SYN-29
    #[test]
    fn every_reason_has_its_own_words_and_fix() {
        let all = [
            Reason::Blocked,
            Reason::NotListening,
            Reason::NotAnswering,
            Reason::OtherNetwork,
            Reason::NotRunning,
            Reason::NoAddress,
            Reason::NotOfCollection,
            Reason::OtherVersion,
            Reason::CodeUsed,
            Reason::WrongDevice,
            Reason::Broken,
        ];
        let says: std::collections::BTreeSet<_> = all.iter().map(|r| explain(*r).says).collect();
        assert_eq!(says.len(), all.len());
        assert!(all.iter().all(|r| !explain(*r).fix.is_empty()));
        assert!(explain(Reason::Blocked).opens_settings, "the block leads to the setting that allows it");
    }
}
