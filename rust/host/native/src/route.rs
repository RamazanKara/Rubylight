//! Translate the bounded ROUTE envelope at the edge. Authorization, request parsing,
//! status codes and bodies are the same Tower service as on paired HTTPS.
use crate::device::Device;
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use butterpollo_stream::tls::ConnectionEnd;
use rubylight_native::{
    Answer, Request as Call,
    wire::{
        route::{HEADERS, MAX_BYTES, REQUEST_HEADERS, RouteAnswer, RouteRequest},
        stream::close,
    },
};
use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH};
use tower::ServiceExt;

fn path(target: &str) -> &str {
    target.split('?').next().unwrap_or_default()
}

pub fn request_limit(json: &[u8]) -> Result<(usize, bool), u32> {
    let route = RouteRequest::decode(json).ok_or(close::FORMAT)?;
    // The extensible wire reader skips unknown keys. Never silently discard a
    // request condition the sender could be relying on before running a change.
    #[derive(serde::Deserialize)]
    struct Fields {
        #[serde(default)]
        headers: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
    }
    let fields = serde_json::from_slice::<Fields>(json).map_err(|_| close::FORMAT)?;
    if fields
        .headers
        .keys()
        .any(|key| !REQUEST_HEADERS.contains(&key.as_str()))
    {
        return Err(close::NOT_ALLOWED);
    }
    let path = path(&route.target);
    if matches!(path, PAKE_START_PATH | PAKE_FINISH_PATH) && route.verb == "POST" {
        return Err(close::NOT_ALLOWED);
    }
    let max = match path {
        "/api/native/v1/files" | "/api/v1/clipboard/blob" => MAX_BYTES as usize,
        p if p.starts_with("/api/v1/file-transfer/chunk/")
            || p.starts_with("/api/native/v1/folders/") && p.ends_with("/content") =>
        {
            MAX_BYTES as usize
        }
        // Existing extractors retain their individual (often much smaller) limits.
        _ => 1 << 20,
    };
    Ok((max, route.bytes > 1 << 20 || reply_limit(path) > 1 << 20))
}

fn reply_limit(target: &str) -> usize {
    match path(target) {
        "/api/native/v1/library" | "/api/native/v1/library/add" => 16 << 20,
        "/api/native/v1/files" | "/api/native/v1/folders" | "/bandwidth-probe" => 4 << 20,
        p if p.ends_with("/entries") => 4 << 20,
        p if p.starts_with("/api/native/v1/hub/covers/") => 16 << 20,
        p if p.ends_with("/content")
            || p.starts_with("/api/v1/clipboard/blob/")
            || p.starts_with("/api/v1/file-transfer/") =>
        {
            MAX_BYTES as usize
        }
        _ => 1 << 20,
    }
}

pub fn refuse(status: StatusCode) -> Answer {
    Answer {
        status: status.as_u16(),
        json: RouteAnswer::default().encode().unwrap().into_bytes(),
        body: vec![],
    }
}

pub async fn dispatch(device: &Device, request: Call, end: ConnectionEnd) -> Result<Answer> {
    let route = RouteRequest::decode(&request.json).context("invalid route")?;
    let limit = reply_limit(&route.target);
    let mut builder = Request::builder()
        .method(route.verb.as_str())
        .uri(&route.target)
        .extension(device.peer.clone())
        .extension(end)
        .header(header::CONTENT_LENGTH, route.bytes);
    if let Some(kind) = route.kind {
        builder = builder.header(header::CONTENT_TYPE, kind)
    }
    // RouteRequest::decode retains only the wire's conditional-header allowlist.
    for (name, value) in route.headers {
        builder = builder.header(name, value);
    }
    let Ok(http) = builder.body(Body::from(request.body)) else {
        return Ok(refuse(StatusCode::BAD_REQUEST));
    };
    ensure!(device.authorized());
    let response = device.service.router.clone().oneshot(http).await.unwrap();
    let (parts, body) = response.into_parts();
    let Ok(body) = to_bytes(body, limit).await else {
        return Ok(refuse(StatusCode::PAYLOAD_TOO_LARGE));
    };
    ensure!(device.authorized());
    let field = |name: &str| parts.headers.get(name)?.to_str().ok().map(str::to_owned);
    let meta = RouteAnswer {
        bytes: body.len() as u64,
        kind: field("content-type"),
        headers: HEADERS
            .into_iter()
            .filter_map(|name| Some((name, field(name)?)))
            .collect(),
    };
    Ok(Answer {
        status: parts.status.as_u16(),
        json: meta.encode().context("invalid reply headers")?.into_bytes(),
        body: body.to_vec(),
    })
}
