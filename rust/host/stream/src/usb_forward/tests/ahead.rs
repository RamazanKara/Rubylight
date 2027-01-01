//! Devices brought before their stream: who may, how long they stay, and who takes them over.

use super::*;

const START: &str = "a1";
const TTL: Duration = Duration::from_secs(rubylight_native_api::usb::AHEAD_SECS);

fn ahead(
    forwarding: &UsbForwarding,
    start: &str,
    request_id: u32,
    rules: Rules,
    now: Instant,
) -> Vec<UsbMessage> {
    let message = Some((2, rules, request(request_id, BUSID)));
    forwarding.ahead(&client(true), start, message, now)
}

fn heard(forwarding: &UsbForwarding, start: &str, now: Instant) -> Vec<UsbMessage> {
    forwarding.ahead(&client(true), start, None, now)
}

#[test]
fn the_checks_are_the_control_streams() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    let ask = |rules| refusal(&ahead(&forwarding, START, 7, rules, now));
    let off = Rules {
        enabled: false,
        ..rules(4)
    };
    let not_allowed = Rules {
        permitted: false,
        ..rules(4)
    };
    assert_eq!(ask(off), Some(UsbReason::Disabled));
    assert_eq!(ask(not_allowed), Some(UsbReason::Permission));
    assert_eq!(ask(rules(0)), Some(UsbReason::Limit));
    assert!(forwarding.list().is_empty());
}

#[test]
fn a_device_no_stream_comes_for_goes_back_after_its_time() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    token(&ahead(&forwarding, START, 1, rules(4), now));
    assert!(forwarding.needs_sweeper() && !forwarding.needs_sweeper());
    assert!(forwarding.sweep_ahead(now + TTL - Duration::from_secs(1)));
    assert_eq!(forwarding.list().len(), 1);
    // Asking what is new does not keep it.
    heard(&forwarding, START, now + TTL - Duration::from_secs(1));
    assert!(!forwarding.sweep_ahead(now + TTL));
    assert!(forwarding.list().is_empty());
    assert!(heard(&forwarding, START, now + TTL).is_empty());
    assert!(!forwarding.needs_sweeper(), "nothing is left to look after");
}

#[test]
fn a_launch_keeps_it_however_long_that_prepares() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    let uuid = client(true).uuid;
    assert!(
        forwarding.launching(&uuid, None).is_none(),
        "nothing was brought"
    );
    token(&ahead(&forwarding, START, 1, rules(4), now));
    let launch = forwarding.launching(&uuid, Some(START)).unwrap();
    assert!(forwarding.sweep_ahead(now + TTL * 10));
    assert_eq!(forwarding.list().len(), 1);
    // Refused, or nobody came to its stream: the time starts anew.
    drop(launch);
    assert!(forwarding.sweep_ahead(now + TTL / 2));
    assert!(!forwarding.sweep_ahead(Instant::now() + TTL));
    assert!(forwarding.list().is_empty());
}

#[test]
fn the_stream_goes_on_with_it_and_ends_it() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    let uuid = client(true).uuid;
    token(&ahead(&forwarding, START, 1, rules(4), now));
    // Another device's stream leaves it alone, and so does one whose launch named nothing.
    forwarding.join("uuid-other", "session-2", Some(START));
    forwarding.join(&uuid, "session-0", None);
    drop(forwarding.end_session("session-0"));
    forwarding.join(&uuid, SESSION, Some(START));
    assert!(!forwarding.sweep_ahead(now + TTL * 10));
    assert_eq!(forwarding.list().len(), 1);

    // A request that was under way is the stream's as well, and its answer goes there.
    assert!(ahead(&forwarding, START, 2, rules(4), now).is_empty());
    assert!(heard(&forwarding, START, now).is_empty());
    token(&forwarding.take(SESSION, now));
    assert_eq!(forwarding.list().len(), 2);
    forwarding.on_message(
        SESSION,
        &client(true),
        2,
        rules(4),
        UsbMessage::Detach { request_id: 1 },
    );
    assert_eq!(forwarding.list().len(), 1);

    // The stream took this start; the next one's devices are not its own.
    token(&ahead(&forwarding, "b2", 1, rules(4), now));
    drop(forwarding.end_session(SESSION));
    assert_eq!(forwarding.list().len(), 1);
    forwarding.join(&uuid, "session-3", Some("b2"));
    drop(forwarding.end_session("session-3"));
    assert!(forwarding.list().is_empty());
}

/// A device whose driver or password took longer than the start of the game.
#[test]
fn a_device_that_arrives_late_is_the_running_streams() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    let uuid = client(true).uuid;
    drop(forwarding.launching(&uuid, Some(START)).unwrap());
    forwarding.join(&uuid, SESSION, Some(START));
    // The answer goes to the stream, which keeps the device for as long as it runs.
    assert!(ahead(&forwarding, START, 1, rules(4), now).is_empty());
    token(&forwarding.take(SESSION, now));
    assert!(!forwarding.needs_sweeper(), "it waits for no stream");
    forwarding.sweep_ahead(now + TTL * 10);
    assert_eq!(forwarding.list().len(), 1);
    // And gives it back at once.
    let back = UsbMessage::Detach { request_id: 1 };
    forwarding.on_message(SESSION, &client(true), 2, rules(4), back);
    assert!(forwarding.list().is_empty());

    // The next start's devices are not this stream's, which may still be ending.
    drop(forwarding.launching(&uuid, Some("b2")).unwrap());
    token(&ahead(&forwarding, "b2", 1, rules(4), now));
    drop(forwarding.end_session(SESSION));
    assert_eq!(forwarding.list().len(), 1);
}

#[test]
fn a_new_start_gives_back_what_an_earlier_one_left() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let now = Instant::now();
    token(&ahead(&forwarding, START, 1, rules(1), now));
    token(&ahead(&forwarding, "b2", 1, rules(1), now));
    assert_eq!(forwarding.list().len(), 1);
    // One that launches first and brings something later does the same.
    drop(forwarding.launching(&client(true).uuid, Some("c3")));
    assert!(forwarding.list().is_empty());
}

#[test]
fn a_locked_pc_takes_it_once_somebody_signs_in() {
    let (vhci, _) = FakeVhci::new(true);
    vhci.locked.store(true, Ordering::Relaxed);
    let forwarding = forwarding(vhci.clone());
    let now = Instant::now();
    let waiting = ahead(&forwarding, START, 1, rules(4), now);
    assert!(matches!(
        waiting[..],
        [UsbMessage::Status {
            state: UsbState::Waiting,
            reason: UsbReason::Locked,
            ..
        }]
    ));
    assert!(heard(&forwarding, START, now).is_empty());
    forwarding.join(&client(true).uuid, SESSION, Some(START));
    vhci.locked.store(false, Ordering::Relaxed);
    let deadline = Instant::now() + Duration::from_secs(5);
    let messages = loop {
        let messages = forwarding.take(SESSION, Instant::now());
        if !messages.is_empty() || Instant::now() > deadline {
            break messages;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    token(&messages);
}

/// A stream's control loop goes on after a moment; the game would start without the device.
#[test]
fn a_busy_pc_gets_time_to_say_that_it_is_not_locked() {
    let slow = || {
        let (vhci, _) = FakeVhci::new(true);
        let nap = || std::thread::sleep(Duration::from_millis(200));
        *vhci.while_asked.lock().unwrap() = Some(Box::new(nap));
        forwarding(vhci)
    };
    let (stream, now) = (slow(), Instant::now());
    let ask = (2, rules(4), request(1, BUSID));
    stream.message(SESSION, &client(true), ask, Duration::from_millis(10));
    assert!(matches!(
        stream.take(SESSION, now)[..],
        [UsbMessage::Status {
            state: UsbState::Waiting,
            ..
        }]
    ));
    token(&ahead(&slow(), START, 1, rules(4), now));
}

#[test]
fn a_late_device_goes_back_when_its_stream_ends_at_that_moment() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci.clone());
    let now = Instant::now();
    let uuid = client(true).uuid;
    drop(forwarding.launching(&uuid, Some(START)).unwrap());
    forwarding.join(&uuid, SESSION, Some(START));
    let ending = forwarding.clone();
    *vhci.while_asked.lock().unwrap() = Some(Box::new(move || drop(ending.end_session(SESSION))));
    assert!(ahead(&forwarding, START, 1, rules(4), now).is_empty());
    assert!(
        forwarding.list().is_empty(),
        "nobody is left to give it back"
    );
    // The next stream finds nothing of it to look for.
    assert!(forwarding.take("next", now).is_empty());
    assert!(!forwarding.queued(), "nobody is left to hear about it");
}
