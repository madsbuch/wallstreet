//! Sync between the investor's own devices on the local network (Tandem).
//!
//! * `store`: the record of every row's changes, kept by triggers, and merging.

pub mod session;
pub mod store;
pub mod wire;

#[cfg(test)]
mod tests;
