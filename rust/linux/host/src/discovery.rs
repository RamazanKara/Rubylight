//! The optional mDNS announcement that lets clients on the same network find this server.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/network/discovery.rs` of Rubylight, by
//! RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use anyhow::{Context, Result};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::{net::IpAddr, time::Duration};

/// How long stopping waits for the goodbye packets.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

pub(crate) struct Announcement(ServiceDaemon);

impl Announcement {
    /// Announces `name` at `bind`, on that address's network only.
    pub(crate) fn start(name: &str, bind: IpAddr, http_port: u16) -> Result<Self> {
        let daemon = ServiceDaemon::new().context("could not start the network announcement")?;
        let announcement = Self(daemon);
        announcement.0.disable_interface(IfKind::All)?;
        announcement.0.enable_interface(IfKind::Addr(bind))?;
        // A host name of its own: the PC's real one belongs to Avahi.
        let hostname = format!("{}.local.", host_label(name));
        let service = ServiceInfo::new(
            "_nvstream._tcp.local.",
            &service_label(name),
            &hostname,
            bind,
            http_port,
            None,
        )?;
        announcement.0.register(service)?;
        Ok(announcement)
    }

    pub(crate) fn stop(self) {
        if let Ok(done) = self.0.shutdown() {
            // Best effort: clients forget the server on their own when the goodbye is lost.
            let _ = done.recv_timeout(SHUTDOWN_WAIT);
        }
    }
}

/// `name` within the 63 bytes of one DNS label, where a dot would end it.
fn service_label(name: &str) -> String {
    let mut label = String::new();
    for c in name.chars() {
        if label.len() + c.len_utf8() > 63 {
            break;
        }
        label.push(if c == '.' { ' ' } else { c });
    }
    label
}

/// `name` as letters, digits and hyphens, within one DNS label.
fn host_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(63)
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() {
        "rubylight-test".to_owned()
    } else {
        label.to_owned()
    }
}
