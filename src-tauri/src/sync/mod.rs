//! Sync between the investor's own devices on the local network (Tandem).
//!
//! * `store`: the record of every row's changes, kept by triggers, and merging.
//! * `wire`: the Noise channel between two devices.
//! * `session`: one conversation: who they are, pairing, pulling each other's changes.
//! * `discovery`: finding the others by mDNS and broadcast.
//! * `pairing`: the codes a device shows so another can join.
//! * `diagnose`: why a device can't be reached, and what to do.
//! * `runtime`: sync as it runs in the app; `app`: the app as sync's host.
//! * `snapshots`: copies of the database to go back to.
//! * `background`: a round of sync while the app is closed (Android).

pub(crate) mod app;
pub mod background;
pub mod diagnose;
pub mod discovery;
pub mod pairing;
pub mod runtime;
pub mod session;
pub mod snapshots;
pub mod store;
pub mod wire;

#[cfg(test)]
mod tests;

/// This device's name, as the others show it.
pub fn device_name() -> String {
    let named = if cfg!(target_os = "macos") {
        std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
    } else if cfg!(target_os = "android") {
        Some("Android device".to_string())
    } else {
        std::fs::read_to_string("/etc/hostname").ok()
    };
    named.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "This device".into())
}
