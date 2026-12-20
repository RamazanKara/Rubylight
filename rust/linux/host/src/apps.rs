//! The app list and the covers of its games.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/nvhttp.rs` of Rubylight, by RamazanKara
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{
    Shared,
    tls::Connection,
    xml::{self, Status},
};
use axum::{
    Extension,
    extract::{Query, State},
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use butterpollo_session::state::LIST_APPS;
use serde::Deserialize;

fn not_paired() -> Response {
    xml::reply(Status::Unauthorized, "This device is not paired", &[])
}

pub(crate) async fn applist(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    if !host
        .device(&connection)
        .is_some_and(|device| device.allows(LIST_APPS))
    {
        return not_paired();
    }
    let entries = tokio::task::spawn_blocking(move || host.entries());
    let Ok(entries) = entries.await else {
        return xml::reply(Status::Internal, "Reading the games failed", &[]);
    };
    let mut list = String::new();
    for (index, entry) in entries.iter().enumerate() {
        let fields: String = [
            ("AppTitle", entry.title.as_str()),
            ("UUID", &entry.uuid().to_string()),
            ("IDX", &index.to_string()),
            ("ID", &entry.id.to_string()),
            ("IsHdrSupported", "0"),
        ]
        .into_iter()
        .map(|(name, value)| xml::element(name, value))
        .collect();
        list.push_str(&format!("<App>{fields}</App>"));
    }
    xml::response(xml::document(Status::Ok, "OK", &list))
}

#[derive(Deserialize)]
pub(crate) struct Asset {
    appid: u32,
}

/// The cover of one app, or 404, for which clients show its title.
pub(crate) async fn appasset(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(asset): Query<Asset>,
) -> Response {
    if !host
        .device(&connection)
        .is_some_and(|device| device.allows(LIST_APPS))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    cover(host, asset).await
}

pub(crate) async fn cover(host: Shared, asset: Asset) -> Response {
    let cover = tokio::task::spawn_blocking(move || {
        let entries = host.entries();
        let entry = entries.iter().find(|entry| entry.id == asset.appid)?;
        entry
            .cover
            .as_ref()?
            .load()
            .inspect_err(|error| tracing::warn!("no cover: {error:#}"))
            .ok()
    });
    let Ok(Some(cover)) = cover.await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let kind = if cover.starts_with(b"\x89PNG") {
        "image/png"
    } else if cover.starts_with(b"RIFF") {
        "image/webp"
    } else {
        "image/jpeg"
    };
    ([(CONTENT_TYPE, kind)], cover).into_response()
}
