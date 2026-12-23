//! The reason a client hears when the host restarts for a Windows session switch.
use super::*;

#[test]
fn a_client_that_asked_hears_the_host_restarts_for_a_session_switch() {
    assert_eq!(
        termination_reason_for(true, true, false, false),
        SESSION_SWITCH_TERMINATION
    );
    // Before a failure: Windows took the stream's display away with the session.
    assert_eq!(
        termination_reason_for(true, true, true, false),
        SESSION_SWITCH_TERMINATION
    );
    assert_eq!(
        termination_reason_for(true, true, true, true),
        SESSION_SWITCH_TERMINATION
    );
}

#[test]
fn other_clients_and_other_stops_keep_the_reasons_moonlight_knows() {
    // Stock Moonlight closes quietly on 0x80030023 and would show an unknown code as an error.
    assert_eq!(
        termination_reason_for(true, false, false, false),
        0x8003_0023
    );
    assert_eq!(
        termination_reason_for(false, true, false, false),
        0x8003_0023
    );
    assert_eq!(termination_reason_for(false, true, true, true), 0x800E_9403);
    assert_eq!(
        termination_reason_for(false, true, true, false),
        0x8000_4005
    );
    assert_eq!(
        termination_reason_for(true, false, true, false),
        0x8000_4005
    );
}

fn asked(id: &str) -> Arc<Session> {
    let mut launch = launch(id, Role::Stream);
    launch
        .options
        .insert(SESSION_SWITCH_LAUNCH_PARAMETER.into(), "1".into());
    Session::new(launch, Negotiated::default())
}

/// A mismatch that passes, or a stream that ends beside a switch, marks nothing: the next stream
/// of the same host ends with the ordinary reason.
#[test]
fn a_switch_told_to_one_stream_leaves_no_mark_for_the_next() {
    let first = asked("first");
    assert_eq!(
        first.termination_reason_when(Switch::ComesBack),
        SESSION_SWITCH_TERMINATION
    );
    assert!(!session_switching());
    assert_eq!(asked("next").termination_reason(), 0x8003_0023);
    let plain = Session::new(launch("plain", Role::Stream), Negotiated::default());
    assert_eq!(
        plain.termination_reason_when(Switch::ComesBack),
        0x8003_0023
    );
}

/// Another account is there now: the stream that asked ends quietly, also when it failed because
/// Windows took its display away. A client that did not ask hears what it always did.
#[test]
fn a_stream_that_stays_away_ends_quietly() {
    let stream = asked("away");
    stream.fail("the display went with the session");
    assert_eq!(
        stream.termination_reason_when(Switch::StaysAway),
        0x8003_0023
    );
    assert_eq!(stream.termination_reason_when(Switch::No), 0x8000_4005);
    let plain = Session::new(launch("plain", Role::Stream), Negotiated::default());
    plain.fail("the display went with the session");
    assert_eq!(
        plain.termination_reason_when(Switch::StaysAway),
        0x8000_4005
    );
}

#[test]
fn a_returned_launch_keeps_whom_it_came_back_for() {
    use session_return::Returned;
    let mut launch = launch("back", Role::Stream);
    assert_eq!(launch.returned(), None);
    for account in [Some("S-1-5-21-1".to_owned()), None] {
        launch.set_returned(Returned(account.clone()));
        assert_eq!(launch.clone().returned(), Some(Returned(account)));
    }
}

#[test]
fn the_last_input_is_the_latest_of_any_kind() {
    use rubylight_wire::input::Input;
    let stream = asked("used");
    assert_eq!(stream.last_input(), None);
    stream.note_input(&Input::Relative { x: 1, y: 0 }, Instant::now());
    let ago = stream.last_input().unwrap();
    assert!(ago < Duration::from_secs(5), "{ago:?}");
}
