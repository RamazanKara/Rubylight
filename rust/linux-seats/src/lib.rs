//! Linux multi-seat supervisor rules, security policy, and thin systemd adapter.
//!
//! This standalone workspace is completely separate from Rubylight's main workspace so an
//! ordinary single-player Linux host does not change at all.

#![deny(unsafe_code)]

pub mod cleanup;
pub mod model;
pub mod mounts;
pub mod network;
pub mod pads;
pub mod systemd;
pub mod units;
