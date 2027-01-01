//! Translate only the method. HTTPS and QUIC share the proof, pending PINs, lockouts and approval.
use crate::Service;
use anyhow::Result;
use axum::{
    body::{Body, to_bytes},
    http::{Request, header},
};
use butterpollo_stream::{paired_https::NativePairing, tls};
use rubylight_native::{
    Answer, Request as Call,
    wire::stream::{MAX_JSON, method},
};
use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH};
use serde_json::{Value, json};
use tower::ServiceExt;

pub(crate) fn json_answer(status: u16, value: Value) -> Answer {
    Answer {
        status,
        json: value.to_string().into_bytes(),
        body: vec![],
    }
}

pub(crate) async fn pair(
    service: &Service,
    peer: &tls::Connection,
    request: Call,
) -> Result<Answer> {
    let path = if request.method == method::PAIR_FINISH {
        PAKE_FINISH_PATH
    } else {
        PAKE_START_PATH
    };
    let req = Request::post(path)
        .extension(peer.clone())
        .extension(NativePairing)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(request.json))?;
    let response = service.router.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    let json = to_bytes(response.into_body(), MAX_JSON as usize).await?;
    Ok(Answer {
        status,
        json: json.to_vec(),
        body: vec![],
    })
}
