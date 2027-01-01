//! Rubylight native API v1 interop between `butterpollo_session::native` and `nightjar_core::http::HostClient`.

use crate::common::{AnyClientCertificate, client_identity, device, host_identity};
use butterpollo_crypto::crypto;
use butterpollo_gamestream::reconnect_harness::Harness;
use butterpollo_session::native::{self, SessionSnapshot};
use butterpollo_session::state::{App, Client};
use nightjar_core::http::native_api::library::Library;
use nightjar_core::http::native_api::radeon::SettingsWrite;
use nightjar_core::http::native_api::session::{ActionId, Owner, State};
use nightjar_core::http::{Error, HostClient};
use rubylight_native_api as host_api;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../client/protocol/native-api/tests/fixtures"
);

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{FIXTURES}/{name}.json")).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unregistered_workstation_is_hidden_and_refuses_a_paired_device() -> anyhow::Result<()> {
    use host_api::workstation::{SESSION_PATH, STATUS_PATH, SessionAction, SessionRequest};

    let h = Harness::configured_with(10_000, 1, "", Some(butterpollo_web::native_api::router()))
        .await?;
    let client = device(&h, u32::MAX, &[])?;
    let features = client.native_capabilities()?.features;
    for key in ["workstation.control.v1", "workstation.workspaces.v1"] {
        assert!(!features.iter().any(|feature| feature == key), "{key}");
    }

    let start = SessionRequest {
        request_id: 1,
        attachment: String::new(),
        generation: 1,
        expected_generation: 0,
        expected_revision: 0,
        action: SessionAction::Start {},
    };
    for error in [
        client.workstation_status().unwrap_err(),
        client.workstation_session(&start).unwrap_err(),
    ] {
        let Error::Api { status, error } = error else {
            panic!("expected a structured refusal, got {error:?}");
        };
        assert_eq!(status, 403);
        assert_eq!(error.code, host_api::error::ErrorCode::PermissionRequired);
    }

    // HostClient returns the decoded error only. Check both responses on the
    // same HTTPS listener with the harness's other fully paired device.
    let url = |path: &str| {
        format!(
            "https://127.0.0.1:{}{}{path}",
            h.ports.https,
            host_api::PREFIX
        )
    };
    for request in [
        h.clients[0].get(url(STATUS_PATH)),
        h.clients[0].post(url(SESSION_PATH)).json(&start),
    ] {
        let reply = request.send().await?;
        assert_eq!(reply.status(), 403);
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert_eq!(
            reply.json::<Value>().await?["error"]["code"],
            "permission_required"
        );
    }
    Ok(())
}

fn client(extra: Value) -> Client {
    let mut value = json!({"name": "Phone", "cert": "", "uuid": "me", "perm": (1u32 << 24) | (1 << 25) | (1 << 26)});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn dota() -> App {
    serde_json::from_value(json!({
        "name": "Dota 2", "uuid": "c6f1a9a4-4b51-5f43-9d0b-7a2b1c2d3e4f",
        "launcher-source": "steam", "launcher-id": "570", "image-path": "dota.png"
    }))
    .unwrap()
}

fn suspended_snapshot() -> SessionSnapshot {
    SessionSnapshot {
        revision: 42,
        state: host_api::session::State::Suspended,
        game_running: true,
        owner: Some("me".into()),
        app: Some(host_api::session::SessionApp {
            install_id: "c6f1a9a4-4b51-5f43-9d0b-7a2b1c2d3e4f".into(),
            app_id: 1093052211,
            title: "Dota 2".into(),
        }),
        since_unix_ms: Some(1792303200000),
        suspended_until_unix_ms: Some(1792310400000),
        ..Default::default()
    }
}

#[allow(
    dead_code,
    reason = "method and path retained for Debug failure output; body is asserted"
)]
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct MockHost {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

fn read_request(stream: &mut impl Read) -> Option<(String, String, Vec<u8>)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let header = |name: &str| {
        head.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(|v| v.trim().to_owned())
    };
    let mut words = head.split(' ');
    let (method, target) = (words.next()?.to_owned(), words.next()?.to_owned());
    let mut body = vec![0; header("Content-Length: ").map_or(0, |n| n.parse().unwrap())];
    stream.read_exact(&mut body).unwrap();
    Some((method, target, body))
}

fn serve(handler: impl Fn(&str, &str, &[u8]) -> (u16, String) + Send + 'static) -> MockHost {
    let identity: &crypto::Identity = host_identity();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(Arc::new(AnyClientCertificate(provider)))
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(identity.certificate.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(identity.private_pem.as_bytes()).unwrap(),
            )
            .unwrap(),
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream.unwrap());
            let Some((method, target, body)) = read_request(&mut tls) else {
                continue;
            };
            let path = target
                .split_once('?')
                .map_or(target.as_str(), |(p, _)| p)
                .to_owned();
            log.lock().unwrap().push(Seen {
                method: method.clone(),
                path: path.clone(),
                body: body.clone(),
            });
            let (status, reply) = handler(&method, &path, &body);
            write!(
                tls,
                "HTTP/1.1 {status} Status\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    MockHost { port, seen }
}

#[test]
fn the_hosts_session_view_is_the_session_fixture() {
    let view = native::session_view(&suspended_snapshot(), &client(json!({})));
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        serde_json::from_str::<Value>(&fixture("session")).unwrap()
    );
}

#[test]
fn the_hosts_library_reads_back() {
    let apps = [dota()];
    let host = native::library(
        &apps,
        Some(&native::Scan::new(["steam:570".into()])),
        Some(apps[0].id()),
    );
    let text = serde_json::to_string(&host).unwrap();
    let library: Library = serde_json::from_str(&text).unwrap();
    assert_eq!(library.revision, host.revision);
    let game = &library.games[0];
    assert_eq!(
        (
            game.title.as_str(),
            game.game_id.as_deref(),
            game.installed,
            game.running
        ),
        ("Dota 2", Some("steam:570"), Some(true), true)
    );
    assert_eq!(game.store.as_ref().map(|s| s.name.as_str()), Some("Steam"));
    assert_eq!(
        game.artwork.cover.as_deref(),
        Some(format!("/appasset?appid={}&AssetType=2&AssetIdx=0", apps[0].id()).as_str())
    );
}

#[test]
fn host_native_views_round_trip_through_nightjars_host_client() {
    let apps = [dota()];
    let library = serde_json::to_string(&native::library(&apps, None, None)).unwrap();
    let view = |snapshot: &SessionSnapshot| {
        serde_json::to_string(&native::session_view(
            snapshot,
            &client(json!({"host_control": true})),
        ))
        .unwrap()
    };
    let (suspended, ended) = (
        view(&suspended_snapshot()),
        view(&SessionSnapshot::default()),
    );
    let host = serve(move |method, path, _| match (method, path) {
        ("GET", "/api/native/v1/library") => (200, library.clone()),
        ("GET", "/api/native/v1/session") => (200, suspended.clone()),
        ("POST", "/api/native/v1/session/end") => (200, ended.clone()),
        ("GET", "/api/native/v1/radeon") | ("POST", "/api/native/v1/radeon/settings") => {
            (200, fixture("radeon"))
        }
        _ => (404, "{}".into()),
    });
    let client = HostClient::new("127.0.0.1", 1, client_identity())
        .unwrap()
        .with_https_port(host.port)
        .with_server_certificate_pem(&host_identity().certificate)
        .unwrap();

    assert_eq!(client.library().unwrap().library.games[0].title, "Dota 2");
    let session = client.session().unwrap();
    assert_eq!(
        (session.state, session.owner),
        (State::Suspended, Owner::You)
    );
    assert_eq!(
        client.session_action(ActionId::End).unwrap().state,
        State::Idle
    );
    let write: SettingsWrite = serde_json::from_str(&fixture("settings_write")).unwrap();
    assert!(client.write_radeon(&write).unwrap().host_control);
    let seen = host.seen.lock().unwrap();
    assert!(serde_json::from_slice::<host_api::radeon::SettingsWrite>(&seen[3].body).is_ok());
}

#[test]
fn hub_replay_recognizes_the_hosts_stored_name_and_owner() {
    use butterpollo_session::hub_sync::HubState;
    use host_api::hub::{
        HubSnapshot,
        ProfileScope::{Device, Shared},
        ProfileWrite,
    };
    use nightjar_policy::hub_sync::{MergeOutcome, SyncEngine, merge_three_way};

    for (from, scope, owner) in [
        (None, Device, None),
        (None, Device, Some("")),
        (None, Device, Some("phone#screen2")),
        (None, Shared, Some("")),
        (Some(Device), Shared, None),
        (Some(Device), Shared, Some("shared")),
        (Some(Device), Shared, Some("pad#screen2")),
        (Some(Device), Device, Some("")),
        (Some(Shared), Device, None),
    ] {
        let mut pc = HubState::default();
        let base = from.map(|scope| {
            pc.put_profile(
                "couch",
                "phone",
                true,
                0,
                ProfileWrite {
                    scope,
                    name: "Old".into(),
                    ..Default::default()
                },
                1,
            )
            .unwrap()
            .profile
        });
        let write = ProfileWrite {
            name: "  Couch  ".into(),
            scope,
            owner_device_uuid: owner.map(str::to_owned),
            ..Default::default()
        };
        let mut engine = SyncEngine::default();
        engine.apply_snapshot_200(
            HubSnapshot {
                profiles: base.clone().into_iter().collect(),
                ..Default::default()
            },
            None,
        );
        engine.queue_put("couch".into(), write.clone(), 2);
        let saved = pc
            .put_profile(
                "couch",
                "phone",
                true,
                base.as_ref().map_or(0, |p| p.revision),
                write.clone(),
                2,
            )
            .unwrap()
            .profile;
        assert_eq!(
            merge_three_way(base.as_ref(), &write, &saved),
            MergeOutcome::Applied,
            "{from:?} to {scope:?} with owner {owner:?}"
        );
        engine.apply_snapshot_200(
            HubSnapshot {
                profiles: vec![saved],
                ..Default::default()
            },
            None,
        );
        assert!(engine.confirm_saved_head());
        assert!(engine.conflict.is_none() && engine.outbox.is_empty());
    }
}
