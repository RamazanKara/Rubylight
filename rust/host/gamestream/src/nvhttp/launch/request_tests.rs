//! What an HTTP launch becomes: its typed request, and the refusal of a device that may only join.

use super::{Args, request, start};
use butterpollo_session::state::App;
use butterpollo_stream::{process::launch_with_environment, state::test_support::Fixture};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

/// Command-free fixture. Compare the complete environment (or the first error)
/// from the original argument map and the closed set passed by a typed launch.
#[test]
fn the_typed_launch_keeps_the_prep_and_game_environment() {
    let fixture = Fixture::new();
    let app: App = serde_json::from_value(json!({"name":"Game","uuid":"game-id"})).unwrap();
    let check = |mut args: HashMap<String, String>| {
        let mut closed = request(&args).process_args();
        for values in [&mut args, &mut closed] {
            values.insert("clientName".into(), "Phone".into());
            values.insert("clientUuid".into(), "device".into());
        }
        let environment = |values: &HashMap<String, String>| {
            launch_with_environment(&fixture.host, &app, values, Ok(BTreeMap::new()))
                .map(|running| running.environment().clone())
                .map_err(|error| error.to_string())
        };
        assert_eq!(environment(&closed), environment(&args), "{args:?}");
    };
    check(HashMap::new());
    let mut args = HashMap::from([
        ("mode".into(), "1920x1080x59.940".into()),
        ("scaleFactor".into(), "150".into()),
        ("gcmap".into(), "3".into()),
        ("psmap".into(), "2".into()),
        ("hdrMode".into(), "1".into()),
        ("localAudioPlayMode".into(), "1".into()),
        ("sops".into(), "1".into()),
        ("surroundAudioInfo".into(), "-163643380".into()),
        ("surroundParams".into(), "006".into()),
        ("other".into(), "ignored".into()),
    ]);
    check(args.clone());
    for name in args.clone().keys() {
        for value in ["", "0", "00", " 1", "-1", "4294967296", "bad"] {
            let mut changed = args.clone();
            changed.insert(name.clone(), value.to_owned());
            check(changed);
        }
    }
    args.insert("scaleFactor".into(), "-1".into());
    args.insert("surroundAudioInfo".into(), "not numeric".into());
    check(args);
}

/// An invited client without LAUNCH_APPS sending `/launch` when the requested app is not running
/// starts no app, and is told that it can only join: never which permission to turn on in the
/// console of a friend's PC.
#[test]
fn an_invited_device_that_launches_an_app_is_told_that_it_can_only_join() {
    let f = Fixture::new();
    let _ =
        f.client(butterpollo_session::state::LIST_APPS | butterpollo_session::state::VIEW_STREAMS);
    {
        let mut paired = f.host.paired.write().unwrap();
        paired.clients[0].extra.insert(
            butterpollo_session::invites::MARKER.into(),
            json!({"until": u64::MAX, "permission": "view"}),
        );
        assert!(butterpollo_stream::invites::invited_live(
            &paired.clients[0]
        ));
    }
    let app_id = f.host.apps.read().unwrap()[0].id();
    let mut args = Args::new();
    args.insert("appid".into(), app_id.to_string());
    args.insert("rikey".into(), "00112233445566778899aabbccddeeff".into());
    args.insert("rikeyid".into(), "1".into());
    let response = start(f.host.clone(), f.connection(true), args, false);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let body = runtime
        .block_on(axum::body::to_bytes(response.into_body(), 64 * 1024))
        .unwrap();
    let xml_body = String::from_utf8_lossy(&body);
    assert!(
        xml_body.contains("status_code=\"409\"")
            && xml_body.contains(butterpollo_session::multiclient::INVITED_JOINS_ONLY),
        "expected the invited device's refusal, got: {xml_body}"
    );
    assert!(f.host.current_app.lock().unwrap().is_none());
}
