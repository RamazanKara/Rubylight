//! `/serverinfo`: what a client learns about this server before and after pairing. It
//! leaves out Rubylight's own version, so a client expects no Rubylight extras.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/nvhttp/serverinfo.rs` of Rubylight, by
//! RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{
    Shared,
    tls::Connection,
    xml::{self, Status},
};
use axum::{Extension, extract::State, response::Response};
use std::{net::IpAddr, sync::PoisonError};

pub(crate) async fn serverinfo(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let paired = host.device(&connection).is_some();
    let app = host.current();
    let game = app.as_ref().map_or(0, |app| app.entry.id);
    let state = match app {
        Some(_) => "SUNSHINE_SERVER_BUSY",
        None => "SUNSHINE_SERVER_FREE",
    };
    let unique_id = host
        .paired
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .unique_id
        .clone();
    // The field holds IPv4 only; clients ignore the loopback address.
    let local = match connection.local.ip() {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(_) => "127.0.0.1".to_owned(),
    };
    xml::reply(
        Status::Ok,
        "OK",
        &[
            ("hostname", &host.name),
            ("HostPlatform", "linux"),
            ("appversion", "7.1.431.-1"),
            ("GfeVersion", "3.23.0.74"),
            ("uniqueid", &unique_id),
            ("HttpsPort", &host.https_port.to_string()),
            ("ExternalPort", &host.http_port.to_string()),
            ("MaxLumaPixelsHEVC", "1869449984"),
            ("mac", "00:00:00:00:00:00"),
            ("LocalIP", &local),
            // H.264 and HEVC, 8 bits.
            ("ServerCodecModeSupport", "257"),
            ("PairStatus", if paired { "1" } else { "0" }),
            ("currentgame", &game.to_string()),
            ("state", state),
        ],
    )
}
