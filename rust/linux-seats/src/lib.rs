//! Standalone Linux multi-seat core (`pasta` + `output` nftables + fail-closed idmapped RO
//! game mounts + gamepad-only `pads.sock` broker). Zero changes to single-seat hosts.

#![deny(unsafe_code)]

pub mod model;
pub mod mounts;
pub mod network;
pub mod pads;
pub mod systemd;
