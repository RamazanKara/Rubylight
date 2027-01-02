//! Certificate-fingerprint-bound SPAKE2 PIN pairing endpoints (`POST /access/v1/pake/start`,
//! `POST /access/v1/pake/finish`).
//!
//! Runs over HTTPS with client-certificate proof-of-possession (`tls::Connection::certificate`).
//! The steps are [`crate::pairing::pake`]'s; here are their JSON and status codes. Legacy `/pair`
//! remains untouched for stock Moonlight clients.

use crate::{
    pairing::{
        PinRefused,
        pake::{MAX_MESSAGE, PakeError, Start, finish, start},
    },
    state::Shared,
    tls::Connection,
};
use axum::{
    Extension, Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use butterpollo_crypto::spake2::CONFIRM_LEN;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(super) struct StartRequest {
    unique_id: String,
    #[serde(default)]
    name: Option<String>,
    client_msg_hex: String,
    #[serde(default)]
    otp_auth: Option<String>,
    #[serde(default)]
    salt_hex: Option<String>,
}

#[derive(Serialize)]
struct StartResponse {
    session_id: String,
    host_msg_hex: String,
    host_confirm_hex: String,
    host_cert_pem: String,
}

#[derive(Deserialize)]
pub(super) struct FinishRequest {
    session_id: String,
    client_confirm_hex: String,
}

#[derive(Serialize)]
struct FinishResponse {
    paired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(FinishResponse {
            paired: false,
            error: Some(message.into()),
        }),
    )
        .into_response()
}

/// The certificate whose key this device proved to hold, or the answer to one that proved none.
fn proven(connection: &Connection) -> Result<&[u8], &'static str> {
    if !connection.tls {
        return Err("TLS client authentication required");
    }
    connection
        .certificate
        .as_deref()
        .ok_or("client certificate required")
}

fn refused(error: PakeError) -> Response {
    let status = match &error {
        PakeError::PairingOff
        | PakeError::Refused(_)
        | PakeError::OneTimePin(_)
        | PakeError::WrongOneTimePin
        | PakeError::OtherDevice
        | PakeError::WrongPin(_)
        | PakeError::ApproverRevoked(_) => StatusCode::FORBIDDEN,
        PakeError::TooManyAttempts
        | PakeError::TooManySessions
        | PakeError::Pin(PinRefused::TooMany | PinRefused::TooManyFromAddress) => {
            StatusCode::TOO_MANY_REQUESTS
        }
        PakeError::Pin(PinRefused::AnotherDevice) => StatusCode::CONFLICT,
        PakeError::InvalidId
        | PakeError::InvalidCertificate(_)
        | PakeError::InvalidMessage
        | PakeError::InvalidName(_)
        | PakeError::Handshake(_) => StatusCode::BAD_REQUEST,
        PakeError::Cancelled | PakeError::TimedOut => StatusCode::REQUEST_TIMEOUT,
        PakeError::UnknownSession => StatusCode::NOT_FOUND,
        PakeError::InviteNotCompleted | PakeError::NotSaved | PakeError::Stopped(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    json_error(status, error.to_string())
}

pub(super) async fn pake_start(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    native: Option<Extension<super::NativePairing>>,
    Json(req): Json<StartRequest>,
) -> Response {
    let client_der = match proven(&connection) {
        Ok(der) => der,
        Err(message) => return json_error(StatusCode::FORBIDDEN, message),
    };
    // A message longer than `start` takes isn't worth decoding for a device it may not even answer.
    let client_msg = (req.client_msg_hex.len() <= 2 * MAX_MESSAGE)
        .then(|| hex::decode(&req.client_msg_hex).ok())
        .flatten();
    let request = Start {
        invite_only: native.is_some()
            && !crate::network::peer_at_home(connection.peer, connection.local),
        unique_id: req.unique_id,
        name: req.name,
        client_msg,
        auth: req.otp_auth,
        salt: req.salt_hex,
    };
    match start(&h, client_der, connection.peer, request).await {
        Ok(started) => Json(StartResponse {
            session_id: started.session_id,
            host_msg_hex: hex::encode(started.host_msg),
            host_confirm_hex: hex::encode(started.host_confirm),
            host_cert_pem: h.identity.certificate.clone(),
        })
        .into_response(),
        Err(error) => refused(error),
    }
}

pub(super) async fn pake_finish(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Json(req): Json<FinishRequest>,
) -> Response {
    let client_der = match proven(&connection) {
        Ok(der) => der,
        Err(message) => return json_error(StatusCode::FORBIDDEN, message),
    };
    let confirm = hex::decode(&req.client_confirm_hex)
        .ok()
        .and_then(|bytes| <[u8; CONFIRM_LEN]>::try_from(bytes).ok());
    let Some(confirm) = confirm else {
        return json_error(StatusCode::BAD_REQUEST, "invalid client_confirm_hex");
    };
    match finish(h, client_der, connection.peer, &req.session_id, confirm).await {
        Ok(()) => Json(FinishResponse {
            paired: true,
            error: None,
        })
        .into_response(),
        Err(error) => refused(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_access::CLIENT_DISABLED;
    use crate::pairing::{
        self,
        pake::{ActivePake, MAX_SESSIONS, TOO_MANY_ATTEMPTS},
    };
    use crate::state::PendingPin;
    use butterpollo_crypto::crypto;
    use butterpollo_crypto::spake2::{
        ClientPairing, FINGERPRINT_LEN, HostSpake2Pairing, cert_fingerprint_der,
        identity_fingerprint,
    };
    use butterpollo_session::state::Client;
    use rubylight_protocol::session_cipher::PAKE_MAX_ATTEMPTS;
    use std::{
        net::SocketAddr,
        time::{Duration, Instant},
    };

    fn static_identity(cert_pem: &str, key_pem: &str) -> crypto::Identity {
        crypto::Identity::from_pem(cert_pem.into(), key_pem.into()).unwrap()
    }

    fn test_client_identity() -> crypto::Identity {
        static_identity(
            include_str!("../../../../core/crypto/testdata/test-client.pem"),
            include_str!("../../../../core/crypto/testdata/test-client.key"),
        )
    }

    fn test_other_identity() -> crypto::Identity {
        static_identity(
            include_str!("../../../../core/crypto/testdata/test-other.pem"),
            include_str!("../../../../core/crypto/testdata/test-other.key"),
        )
    }

    fn test_fresh_identity() -> crypto::Identity {
        static_identity(
            include_str!("../../../../core/crypto/testdata/moonlight-tv-client.pem"),
            include_str!("../../../../core/crypto/testdata/moonlight-tv-client.key"),
        )
    }

    fn test_connection(peer: SocketAddr, client_der: Vec<u8>) -> Connection {
        Connection {
            peer,
            local: "127.0.0.1:47984".parse().unwrap(),
            certificate: Some(client_der),
            tls: true,
            second_screen: false,
        }
    }

    fn set_otp(h: &Shared, pin: &str, passphrase: &str) {
        let offer = h.paired.read().unwrap().offer(None);
        h.otp.lock().unwrap().typed = Some(crate::state::OneTimePin {
            pin: pin.into(),
            passphrase: passphrase.into(),
            device_name: "Test Client".into(),
            created: Instant::now(),
            misses: Default::default(),
            permission: None,
            offer,
        });
    }

    fn otp_auth_hex(pin: &str, salt_hex: &str, passphrase: &str) -> String {
        hex::encode(crypto::hash(
            format!("{pin}{salt_hex}{passphrase}").as_bytes(),
        ))
    }

    #[tokio::test]
    async fn fifth_valid_pake_attempt_succeeds_after_four_failures() {
        let f = crate::state::test_support::Fixture::new();
        let client_id = test_client_identity();
        let client_fp = cert_fingerprint_der(&client_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.50:54321".parse().unwrap();
        let conn = test_connection(peer, client_id.der.clone());
        let salt_hex = "0102030405060708090a0b0c0d0e0f10";

        // Burn 4 failed SPAKE2 attempts (wrong PIN on client side -> /finish fails).
        for attempt in 0..(PAKE_MAX_ATTEMPTS - 1) {
            set_otp(&f.host, "1234", "pass");
            let (_, client_msg) = ClientPairing::begin("9999", &client_fp, &host_fp).unwrap();
            let start_resp = pake_start(
                State(f.host.clone()),
                Extension(conn.clone()),
                None,
                Json(StartRequest {
                    unique_id: format!("dev-{attempt}"),
                    name: Some("Phone".into()),
                    client_msg_hex: hex::encode(&client_msg),
                    otp_auth: Some(otp_auth_hex("1234", salt_hex, "pass")),
                    salt_hex: Some(salt_hex.into()),
                }),
            )
            .await;
            assert_eq!(start_resp.status(), StatusCode::OK);
            let body = axum::body::to_bytes(start_resp.into_body(), 64 * 1024)
                .await
                .unwrap();
            let started: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let session_id = started["session_id"].as_str().unwrap().to_owned();

            let finish_resp = pake_finish(
                State(f.host.clone()),
                Extension(conn.clone()),
                Json(FinishRequest {
                    session_id,
                    client_confirm_hex: hex::encode([0u8; CONFIRM_LEN]),
                }),
            )
            .await;
            assert_eq!(finish_resp.status(), StatusCode::FORBIDDEN);
        }

        // The 5th attempt with the right PIN must succeed instead of hitting 429 on /finish.
        let finish_resp = complete_valid_pairing(&f, false).await;
        assert_eq!(finish_resp.status(), StatusCode::OK);
        let finish_body = axum::body::to_bytes(finish_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let finished: serde_json::Value = serde_json::from_slice(&finish_body).unwrap();
        assert_eq!(finished["paired"], serde_json::json!(true));
        assert!(!f.host.pake_sessions.lock().unwrap().locked_out(peer.ip()).0);
    }

    #[tokio::test]
    async fn access_ends_while_a_pake_approval_is_in_flight() {
        let f = crate::state::test_support::Fixture::new();
        let reply = complete_valid_pairing(&f, true).await;
        assert_eq!(reply.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            f.host.paired.read().unwrap().clients[0].name,
            "Parity device"
        );
    }

    async fn complete_valid_pairing(
        f: &crate::state::test_support::Fixture,
        end_before_finish: bool,
    ) -> Response {
        let client_id = test_client_identity();
        let client_fp = cert_fingerprint_der(&client_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.50:54321".parse().unwrap();
        let conn = test_connection(peer, client_id.der.clone());
        let salt_hex = "0102030405060708090a0b0c0d0e0f10";

        set_otp(&f.host, "4321", "pass");
        let (client_pake, client_msg) = ClientPairing::begin("4321", &client_fp, &host_fp).unwrap();
        let start_resp = pake_start(
            State(f.host.clone()),
            Extension(conn.clone()),
            None,
            Json(StartRequest {
                unique_id: "dev-final".into(),
                name: Some("Phone".into()),
                client_msg_hex: hex::encode(&client_msg),
                otp_auth: Some(otp_auth_hex("4321", salt_hex, "pass")),
                salt_hex: Some(salt_hex.into()),
            }),
        )
        .await;
        assert_eq!(start_resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(start_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let started: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = started["session_id"].as_str().unwrap().to_owned();
        let host_msg = hex::decode(started["host_msg_hex"].as_str().unwrap()).unwrap();
        let host_confirm: [u8; 32] = hex::decode(started["host_confirm_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let client_confirm = client_pake.finish(&host_msg, &host_confirm).unwrap();

        if end_before_finish {
            f.client(u32::MAX);
            let mut paired = f.host.paired.write().unwrap();
            paired.clients[0].cert = client_id.certificate;
            paired.clients[0].extra.insert(
                butterpollo_session::state::access::WINDOW.into(),
                serde_json::Value::Null,
            );
        }
        pake_finish(
            State(f.host.clone()),
            Extension(conn),
            Json(FinishRequest {
                session_id,
                client_confirm_hex: hex::encode(client_confirm),
            }),
        )
        .await
    }

    #[tokio::test]
    async fn a_device_with_too_many_attempts_is_told_to_wait() {
        let f = crate::state::test_support::Fixture::new();
        let client_id = test_client_identity();
        let client_fp = cert_fingerprint_der(&client_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.62:55555".parse().unwrap();
        for _ in 0..PAKE_MAX_ATTEMPTS {
            f.host
                .pake_sessions
                .lock()
                .unwrap()
                .record_attempt(peer.ip());
        }
        let (_, client_msg) = ClientPairing::begin("1234", &client_fp, &host_fp).unwrap();
        let refused = pake_start(
            State(f.host.clone()),
            Extension(test_connection(peer, client_id.der.clone())),
            None,
            Json(StartRequest {
                unique_id: "tv".into(),
                name: Some("TV".into()),
                client_msg_hex: hex::encode(&client_msg),
                otp_auth: None,
                salt_hex: None,
            }),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        let body = axum::body::to_bytes(refused.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], TOO_MANY_ATTEMPTS);
        assert!(f.host.pins.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn refused_and_cancelled_starts_say_what_the_legacy_handshake_says() {
        let f = crate::state::test_support::Fixture::new();
        let client_id = test_client_identity();
        let client_fp = cert_fingerprint_der(&client_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.61:55555".parse().unwrap();
        let start = || {
            let (_, client_msg) = ClientPairing::begin("1234", &client_fp, &host_fp).unwrap();
            pake_start(
                State(f.host.clone()),
                Extension(test_connection(peer, client_id.der.clone())),
                None,
                Json(StartRequest {
                    unique_id: "tv".into(),
                    name: Some("TV".into()),
                    client_msg_hex: hex::encode(&client_msg),
                    otp_auth: None,
                    salt_hex: None,
                }),
            )
        };
        async fn said(response: Response) -> (StatusCode, String) {
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            (status, body["error"].as_str().unwrap().to_owned())
        }

        // Someone chooses Cancel on the PC: the waiting PIN goes, and its sender with it.
        let cancel = async {
            while f.host.pins.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            f.host.pins.lock().unwrap().clear();
        };
        let (cancelled, ()) = tokio::join!(start(), cancel);
        assert_eq!(
            said(cancelled).await,
            (
                StatusCode::REQUEST_TIMEOUT,
                pairing::PAIRING_CANCELLED.into()
            )
        );

        // The device is known and switched off: nobody is asked for a PIN.
        let client = Client {
            name: "TV".into(),
            cert: client_id.certificate.clone(),
            uuid: "tv".into(),
            perm: u32::MAX,
            enabled: false,
            extra: Default::default(),
        };
        f.host
            .paired
            .write()
            .unwrap()
            .add(&f.host.paired_path, client)
            .unwrap();
        let refused = tokio::time::timeout(Duration::from_secs(20), start())
            .await
            .expect("the PC asked for a PIN");
        assert_eq!(
            said(refused).await,
            (StatusCode::FORBIDDEN, CLIENT_DISABLED.into())
        );
        assert!(f.host.pins.lock().unwrap().is_empty());

        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("enable_pairing".into(), "false".into());
        assert_eq!(
            said(start().await).await,
            (StatusCode::FORBIDDEN, pairing::PAIRING_OFF.into())
        );
    }

    #[tokio::test]
    async fn pake_start_enforces_per_peer_pending_pin_cap() {
        let f = crate::state::test_support::Fixture::new();
        let client_id = test_client_identity();
        let client_fp = cert_fingerprint_der(&client_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.60:55555".parse().unwrap();
        let conn = test_connection(peer, client_id.der.clone());

        // Pre-populate 2 pending PIN requests from the same peer.
        for idx in 0..2 {
            let (tx, _rx) = tokio::sync::oneshot::channel();
            f.host.pins.lock().unwrap().insert(
                format!("existing-{idx}"),
                PendingPin {
                    request_id: uuid::Uuid::new_v4(),
                    name: format!("Device {idx}"),
                    certificate: "cert".into(),
                    address: peer.ip(),
                    created: Instant::now(),
                    sender: tx,
                },
            );
        }

        let (_, client_msg) = ClientPairing::begin("1234", &client_fp, &host_fp).unwrap();
        let resp = pake_start(
            State(f.host.clone()),
            Extension(conn),
            None,
            Json(StartRequest {
                unique_id: "third-req".into(),
                name: Some("Phone".into()),
                client_msg_hex: hex::encode(&client_msg),
                otp_auth: None,
                salt_hex: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn pake_start_session_cap_does_not_lock_out_peer_and_mismatched_finish_preserves_session()
    {
        let f = crate::state::test_support::Fixture::new();
        let owner_id = test_client_identity();
        let other_id = test_other_identity();
        let owner_fp = cert_fingerprint_der(&owner_id.der);
        let host_fp = identity_fingerprint(&f.host.identity);
        let peer: SocketAddr = "192.168.1.70:55555".parse().unwrap();
        let owner_conn = test_connection(peer, owner_id.der.clone());
        let other_conn = test_connection(peer, other_id.der.clone());
        let salt_hex = "0102030405060708090a0b0c0d0e0f10";

        // Start one valid session for `owner_id`.
        set_otp(&f.host, "1234", "pass");
        let (_, client_msg) = ClientPairing::begin("1234", &owner_fp, &host_fp).unwrap();
        let start_resp = pake_start(
            State(f.host.clone()),
            Extension(owner_conn.clone()),
            None,
            Json(StartRequest {
                unique_id: "owner-dev".into(),
                name: Some("Phone".into()),
                client_msg_hex: hex::encode(&client_msg),
                otp_auth: Some(otp_auth_hex("1234", salt_hex, "pass")),
                salt_hex: Some(salt_hex.into()),
            }),
        )
        .await;
        assert_eq!(start_resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(start_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let started: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = started["session_id"].as_str().unwrap().to_owned();

        // A mismatched certificate calling `/pake/finish` must fail with 403 without evicting
        // the owner's in-flight session.
        let mismatch_resp = pake_finish(
            State(f.host.clone()),
            Extension(other_conn),
            Json(FinishRequest {
                session_id: session_id.clone(),
                client_confirm_hex: hex::encode([0u8; CONFIRM_LEN]),
            }),
        )
        .await;
        assert_eq!(mismatch_resp.status(), StatusCode::FORBIDDEN);
        assert!(
            f.host
                .pake_sessions
                .lock()
                .unwrap()
                .sessions
                .contains_key(&session_id),
            "mismatched /pake/finish must not delete another client's session"
        );

        // Fill the remaining slots up to MAX_SESSIONS with unrelated peers.
        {
            let mut store = f.host.pake_sessions.lock().unwrap();
            let mut idx = 0u32;
            while store.sessions.len() < MAX_SESSIONS {
                let pake = HostSpake2Pairing::from_fingerprints(
                    format!("filler-{idx}"),
                    "Filler".into(),
                    [idx as u8; FINGERPRINT_LEN],
                    host_fp,
                    "1234",
                    None,
                )
                .unwrap();
                store.sessions.insert(
                    format!("filler-sid-{idx}"),
                    ActivePake {
                        pake,
                        pairing_id: format!("filler-{idx}"),
                        cert_pem: String::new(),
                        peer: "192.168.2.1".parse().unwrap(),
                        client_fp: [idx as u8; FINGERPRINT_LEN],
                        permission: None,
                        offer: None,
                        approver: None,
                        created: Instant::now(),
                    },
                );
                idx += 1;
            }
        }

        // A fresh peer rejected for global MAX_SESSIONS saturation must not burn its attempt budget.
        let fresh_id = test_fresh_identity();
        let fresh_fp = cert_fingerprint_der(&fresh_id.der);
        let fresh_peer: SocketAddr = "192.168.1.99:55555".parse().unwrap();
        let fresh_conn = test_connection(fresh_peer, fresh_id.der.clone());
        set_otp(&f.host, "5678", "pass");
        let (_, fresh_msg) = ClientPairing::begin("5678", &fresh_fp, &host_fp).unwrap();
        let cap_resp = pake_start(
            State(f.host.clone()),
            Extension(fresh_conn),
            None,
            Json(StartRequest {
                unique_id: "fresh-dev".into(),
                name: Some("Tablet".into()),
                client_msg_hex: hex::encode(&fresh_msg),
                otp_auth: Some(otp_auth_hex("5678", salt_hex, "pass")),
                salt_hex: Some(salt_hex.into()),
            }),
        )
        .await;
        assert_eq!(cap_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        let mut store = f.host.pake_sessions.lock().unwrap();
        assert!(!store.attempts.contains_key(&fresh_peer.ip()));
        assert!(!store.locked_out(fresh_peer.ip()).0);
    }
}
