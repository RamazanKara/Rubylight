//! The host's facts from a fixture: saved where the console saves them, and
//! without the fixture's names.
use super::*;
use crate::state::test_support::Fixture;
use rubylight_native_api::mcp_ipc::{AssistCall, AssistToken, assist::TOKEN_CHARS};

fn allowed(f: &Fixture) -> (Service, AssistToken) {
    let token = AssistToken::new("c".repeat(TOKEN_CHARS));
    let service = service(&f.host);
    assert!(!service.enabled(), "off by default");
    service.set_enabled(true);
    let call = AssistCall::Request {
        client: "test".into(),
        reason: "test".into(),
    };
    service.call(&token, call).unwrap();
    assert!(service.allow("ask-1"));
    (service, token)
}

#[test]
fn a_running_and_an_ended_stream_are_read_without_the_devices_name() {
    let f = Fixture::new();
    let session = f.session(f.client(0x071f1f00), Role::Stream);
    let app = f.host.apps.read().unwrap()[0].name.clone();
    session.bitrate.store(12_000, Ordering::Relaxed);
    f.host
        .record_session(&session, butterpollo_session::session_history::REASON_ENDED);
    let (service, token) = allowed(&f);
    let live = service.call(&token, AssistCall::Live).unwrap();
    assert!(live.contains(r#""stream":"live-1""#), "{live}");
    assert!(live.contains(r#""bitrate_kbps":12000"#), "{live}");
    let ended = service
        .call(&token, AssistCall::Streams { limit: None })
        .unwrap();
    assert!(ended.contains(r#""stream":"stream-1""#), "{ended}");
    for answer in [&live, &ended] {
        assert!(answer.contains(r#""device":"device-1""#), "{answer}");
        assert!(!answer.contains("Parity device"), "{answer}");
        assert!(!answer.contains("parity-device"), "{answer}");
        if !Redactor::public_app(&app) {
            assert!(!answer.contains(&app), "{answer}");
        }
    }
}

#[test]
fn a_devices_own_setting_is_saved_and_cleared() {
    let f = Fixture::new();
    let client = f.client(0x071f1f00);
    let facts = Facts(f.host.clone());
    let step = |setting, expected: Option<&str>, next: Option<&str>| {
        [Step {
            setting,
            expected: expected.map(str::to_owned),
            next: next.map(str::to_owned),
        }]
    };
    facts
        .save_device(&client.uuid, &step("max_bitrate", None, Some("20000")))
        .unwrap();
    assert_eq!(facts.devices()[0].settings["max_bitrate"], "20000");
    let refused = facts.save_device(&client.uuid, &step("bitrate_adaptation", None, Some("x")));
    assert!(matches!(refused, Err(Refusal::Failed(_))));
    let late = facts.save_device(&client.uuid, &step("max_bitrate", None, Some("9000")));
    assert_eq!(late, Err(Refusal::Changed("max_bitrate".into())));
    assert_eq!(facts.devices()[0].settings.len(), 1, "nothing half saved");
    facts
        .save_device(&client.uuid, &step("max_bitrate", Some("20000"), None))
        .unwrap();
    assert!(facts.devices()[0].settings.is_empty());
    assert_eq!(facts.save_device("nobody", &[]), Err(Refusal::Gone));
}

#[test]
fn the_logs_end_starts_at_a_whole_line() {
    let f = Fixture::new();
    let path = f.host.directory.join("end.log");
    std::fs::write(&path, "first line\nsecond line\nthird\n").unwrap();
    assert_eq!(maintenance::log_end(&path, 14), "third\n");
    assert_eq!(
        maintenance::log_end(&path, 1000),
        "first line\nsecond line\nthird\n"
    );
    assert_eq!(maintenance::log_end(&f.host.directory.join("none"), 10), "");
}
