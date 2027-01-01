//! `GET /audio/party` and `POST /audio/party` (`docs/native-api.md`, "Couch Party Audio")
//! through the Native API v1 router.

use super::*;
use rubylight_native_api::party_audio::{DuckingLevel, HostOutputMode, PartyAudioState, reason};

async fn write_party(s: &Setup, connection: &Connection, body: &str) -> Reply {
    send(
        &s.f,
        true,
        connection,
        "POST",
        &format!("{PREFIX}/audio/party"),
        Some("application/json"),
        body,
    )
    .await
}

fn party(reply: &Reply) -> PartyAudioState {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
    serde_json::from_slice(&reply.body).unwrap()
}

fn paired_client(s: &Setup, uuid: &str) -> Client {
    s.host()
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .find(|c| c.uuid == uuid)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn idle_party_audio_reports_no_session_and_rejects_writes() {
    let s = Setup::new();
    let idle = party(&s.get("/audio/party").await);
    assert!(!idle.active);
    assert_eq!(idle.reason.as_deref(), Some(reason::NO_SESSION));
    assert!(idle.slots.is_empty());

    write_party(&s, &s.connection, r#"{"own_mix":{"game_volume_pct":80}}"#)
        .await
        .assert_error(409, "no_session");

    let lister = Setup::with(LIST);
    lister
        .get("/audio/party")
        .await
        .assert_error(403, "permission_required");
    write_party(&lister, &lister.connection, r#"{"own_mix":{"muted":true}}"#)
        .await
        .assert_error(403, "permission_required");
}

#[tokio::test]
async fn owner_and_guest_mix_permissions_and_host_output_guard() {
    let s = Setup::new();
    let _owner = s.streaming();

    let guest_conn = other_device(&s.f, VIEW, false);
    let mut guest_launch = s.f.launch(paired_client(&s, "other-device"), Role::Stream);
    guest_launch.options.guest = Some(1);
    let guest_session = Session::new(
        guest_launch,
        butterpollo_media_policy::rtsp::Negotiated::default(),
    );
    s.host()
        .sessions
        .lock()
        .unwrap()
        .active
        .insert(guest_session.launch.id.clone(), guest_session.clone());

    let owner_state = party(&s.get("/audio/party").await);
    assert!(owner_state.active);
    assert!(owner_state.caller_is_owner);
    assert_eq!(owner_state.slots.len(), 2);
    assert_eq!(owner_state.own_mix.ducking, DuckingLevel::Off);
    assert_eq!(owner_state.host_output.mode, HostOutputMode::RemoteOnly);

    let guest_slot_id = owner_state
        .slots
        .iter()
        .find(|slot| !slot.is_self)
        .unwrap()
        .slot_id;
    let owner_slot_id = owner_state.caller_slot_id;

    // Guest can read and adjust its own mix + per-slot mute/pan for owner's voice.
    let guest_state = party(&api(&s.f, &guest_conn, "GET", "/audio/party").await);
    assert!(!guest_state.caller_is_owner);
    assert!(!guest_state.host_output.configurable);
    assert_eq!(
        guest_state.host_output.reason.as_deref(),
        Some(reason::NOT_SESSION_OWNER)
    );

    let guest_updated = party(
        &write_party(
            &s,
            &guest_conn,
            &format!(
                r#"{{"own_mix":{{"game_volume_pct":70,"voice_volume_pct":150,"ducking":"clear","muted":false}},"slot_updates":[{{"slot_id":{owner_slot_id},"muted_for_me":true,"volume_pct":90,"pan":-40}}]}}"#
            ),
        )
        .await,
    );
    assert_eq!(guest_updated.own_mix.game_volume_pct, 70);
    assert_eq!(guest_updated.own_mix.voice_volume_pct, 150);
    assert_eq!(guest_updated.own_mix.ducking, DuckingLevel::Clear);
    let owner_seen_by_guest = guest_updated
        .slots
        .iter()
        .find(|slot| slot.slot_id == owner_slot_id)
        .unwrap();
    assert!(owner_seen_by_guest.muted_for_me);
    assert_eq!(owner_seen_by_guest.pan, -40);

    // Owner's own mix is unaffected by guest's per-slot mute.
    let owner_after_guest = party(&s.get("/audio/party").await);
    assert_eq!(owner_after_guest.own_mix.game_volume_pct, 100);
    assert!(
        !owner_after_guest
            .slots
            .iter()
            .find(|slot| slot.slot_id == guest_slot_id)
            .unwrap()
            .muted_for_me
    );

    // Guest attempting to toggle PC speaker output is refused with 409 not_session_owner.
    write_party(&s, &guest_conn, r#"{"host_output_mode":"couch_mirror"}"#)
        .await
        .assert_error(409, "not_session_owner");

    // Out-of-range values return 400 invalid_request.
    for bad in [
        r#"{}"#,
        r#"{"own_mix":{"game_volume_pct":150}}"#,
        r#"{"own_mix":{"voice_volume_pct":250}}"#,
        r#"{"slot_updates":[{"slot_id":1,"pan":120}]}"#,
    ] {
        write_party(&s, &s.connection, bad)
            .await
            .assert_error(400, "invalid_request");
    }
}
