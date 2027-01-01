//! Admission and binding tests. Exercise real loopback UDP for the challenge.
use super::*;
use crate::state::test_support::Fixture;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::session::Role;
use std::net::UdpSocket;

const REQUEST: Request = Request {
    wanted_kbps: 28_284,
    link_mbps: 0,
};

fn pending(f: &Fixture) -> (Launch, LaunchCheck) {
    let launch = f.launch(f.client(LAUNCH), Role::Stream);
    f.host
        .sessions
        .lock()
        .unwrap()
        .pending
        .insert(launch.id.clone(), launch.clone());
    let args = LaunchCheck {
        wanted_kbps: REQUEST.wanted_kbps,
        link_mbps: 0,
        path: Path::Local,
        ticket: None,
    };
    (launch, args)
}

#[test]
fn an_internet_peer_can_check_at_launch_but_never_while_browsing() {
    let f = Fixture::new();
    let mut c = f.connection(true);
    c.peer = "203.0.113.1:4096".parse().unwrap();
    let client = f.client(LAUNCH);
    assert!(idle(&f.host, &c, &client.uuid, REQUEST).is_none());
    let (l, args) = pending(&f);
    assert!(launch(&f.host, &c, &l, &args).is_some());
}

#[test]
fn the_paired_address_has_to_answer_and_still_have_permission() {
    let f = Fixture::new();
    let client = f.client(LAUNCH);
    let c = f.connection(true);
    let h = &f.host;
    let job = idle(h, &c, &client.uuid, REQUEST).unwrap();
    assert!(idle(h, &c, &client.uuid, REQUEST).is_none());
    let sender = Arc::new(ReplySocket::bind("127.0.0.1:0").unwrap());
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let addr = socket.local_addr().unwrap();
    let token = job.token().unwrap();
    let hello = Message::Hello.encode(token);
    receive(h, &sender, &hello, "127.0.0.2:40000".parse().unwrap(), None);
    receive(h, &sender, &Message::Hello.encode(token ^ 1), addr, None);
    assert!(
        h.auto_rate
            .0
            .lock()
            .unwrap()
            .job
            .as_ref()
            .unwrap()
            .challenge
            .is_none()
    );
    receive(h, &sender, &hello, addr, None);
    let mut reply = [0; wire::HEADER];
    assert_eq!(socket.recv(&mut reply).unwrap(), wire::HEADER);
    let (ticket, Message::Challenge(nonce)) = Message::decode(&reply).unwrap() else {
        panic!()
    };
    assert_eq!(ticket, token);
    let other = UdpSocket::bind("127.0.0.1:0").unwrap();
    receive(h, &sender, &hello, other.local_addr().unwrap(), None);
    receive(h, &sender, &hello, addr, None);
    assert_eq!(socket.recv(&mut reply).unwrap(), wire::HEADER);
    assert_eq!(
        Message::decode(&reply),
        Some((token, Message::Challenge(nonce)))
    );
    receive(
        h,
        &sender,
        &Message::Start(nonce ^ 1).encode(token),
        addr,
        None,
    );
    assert!(
        h.auto_rate
            .0
            .lock()
            .unwrap()
            .job
            .as_ref()
            .unwrap()
            .started
            .is_none()
    );
    h.paired.write().unwrap().clients[0].perm = 0;
    receive(h, &sender, &Message::Start(nonce).encode(token), addr, None);
    assert!(h.auto_rate.0.lock().unwrap().job.is_none());
}

#[test]
fn a_page_never_competes_with_another_device_or_holds_the_launch_turn() {
    let f = Fixture::new();
    let h = &f.host;
    let client = f.client(LAUNCH);
    let offer = || idle(h, &f.connection(true), &client.uuid, REQUEST);
    h.work_setup.set_busy_for_test(true);
    assert!(offer().is_none());
    h.work_setup.set_busy_for_test(false);
    h.webrtc_links.put(
        "guest".into(),
        Box::new(crate::webrtc_bridge::DummyMediaLink),
    );
    assert!(offer().is_none());
    h.webrtc_links.discard("guest");
    let sessions = h.sessions.lock().unwrap();
    assert!(offer().is_none());
    drop(sessions);
    let turn = h.launch_transition.lock().unwrap();
    assert!(offer().is_none());
    assert!(allowed(h, None), "an in-flight check leaves the turn alone");
    drop(turn);
    assert!(offer().is_some());
}

#[test]
fn a_new_launch_preempts_a_page_and_a_pending_or_active_stream_excludes_it() {
    let f = Fixture::new();
    let client = f.client(LAUNCH);
    let h = &f.host;
    let c = f.connection(true);
    idle(h, &c, &client.uuid, REQUEST).unwrap();
    let live = h
        .auto_rate
        .0
        .lock()
        .unwrap()
        .job
        .as_ref()
        .unwrap()
        .live
        .clone();
    h.auto_rate.cancel_idle();
    assert!(!live.load(Ordering::Acquire));
    assert!(idle(h, &c, &client.uuid, REQUEST).is_none());
    let s = f.session(client.clone(), Role::Stream);
    assert!(!allowed(h, None));
    assert!(!allowed(h, Some(&s.launch.id)));
    h.sessions.lock().unwrap().active.clear();
    h.sessions
        .lock()
        .unwrap()
        .pending
        .insert(s.launch.id.clone(), s.launch.clone());
    assert!(!allowed(h, None));
    assert!(allowed(h, Some(&s.launch.id)));
    h.sessions.lock().unwrap().claim(&s.launch.id).unwrap();
    assert!(!allowed(h, Some(&s.launch.id)));
}

#[test]
fn an_answer_is_bound_to_the_route_and_budget_and_used_once() {
    for case in [
        "matching",
        "expired",
        "late RTSP",
        "other path",
        "lower wish",
        "higher wish",
        "wrong ticket",
        "newer host",
    ] {
        let f = Fixture::new();
        let h = &f.host;
        let (l, mut args) = pending(&f);
        let c = f.connection(true);
        let mut a = Answer {
            route: Route::new(&l.client.uuid, c.peer, 0),
            ticket: "one".into(),
            at: Instant::now(),
            tested: REQUEST.wanted_kbps,
            delivered: 9_000,
        };
        args.ticket = Some("one".into());
        match case {
            "expired" => a.at -= wire::FRESH,
            "other path" => a.route.interface ^= 1,
            "lower wish" => a.tested += 1,
            "higher wish" => a.tested -= 1,
            "wrong ticket" => a.ticket = "two".into(),
            "newer host" => a.route.address = "127.0.0.2".parse().unwrap(),
            _ => {}
        }
        h.auto_rate.0.lock().unwrap().pages.push(a);
        assert!(launch(h, &c, &l, &args).is_none());
        let session = Session::new(
            l,
            Negotiated {
                configured_bitrate_kbps: REQUEST.wanted_kbps,
                ..Default::default()
            },
        );
        if case == "late RTSP" {
            h.auto_rate.0.lock().unwrap().start.as_mut().unwrap().at -= wire::FRESH;
        }
        let result = h.auto_rate.take_start(&session);
        assert_eq!(
            result,
            matches!(case, "matching" | "higher wish").then_some(9_000),
            "{case}"
        );
        assert_eq!(h.auto_rate.take_start(&session), None);
        assert!(h.auto_rate.0.lock().unwrap().pages.is_empty());
    }
}

#[test]
fn only_remote_mobile_or_a_recent_early_cut_can_spend_launch_time() {
    for case in ["first", "remote", "mobile", "cut", "old", "other", "clean"] {
        let f = Fixture::new();
        let h = &f.host;
        let (l, mut args) = pending(&f);
        let c = f.connection(true);
        if matches!(case, "remote" | "mobile") {
            args.path = if case == "mobile" {
                Path::Mobile
            } else {
                Path::Remote
            };
            args.wanted_kbps = 120000;
        }
        if matches!(case, "cut" | "old" | "other" | "clean") {
            let session = Session::new(l.clone(), Negotiated::default());
            session.stats.early_link_cut.store(true, Ordering::Release);
            drop(h.configure_keyframe_loss(&session, false));
            match case {
                "other" => {
                    args.link_mbps = 1000;
                }
                "old" => h.auto_rate.0.lock().unwrap().cuts[0].1 -= Duration::from_secs(86401),
                "clean" => {
                    session.stats.early_link_cut.store(false, Ordering::Release);
                    drop(h.configure_keyframe_loss(&session, false));
                }
                _ => {}
            }
        }
        let result = launch(h, &c, &l, &args).and_then(|v| Offer::from_launch(&v));
        assert_eq!(
            result.is_some(),
            matches!(case, "remote" | "mobile" | "cut"),
            "{case}"
        );
        if case == "mobile" {
            let offer = result.unwrap();
            assert!(offer.packets() * wire::WIRE <= 1_000_000);
        }
    }
}

#[test]
fn reset_while_streaming_cannot_recreate_the_launch_flag() {
    for pacing in [true, false] {
        let f = Fixture::new();
        let h = &f.host;
        let (l, args) = pending(&f);
        let session = Session::new(l.clone(), Negotiated::default());
        let guard = h.configure_keyframe_loss(&session, pacing);
        session.stats.early_link_cut.store(true, Ordering::Release);
        h.reset_keyframe_loss(&l.client.uuid).unwrap();
        drop(guard);
        assert!(launch(h, &f.connection(true), &l, &args).is_none());
        assert!(h.auto_rate.0.lock().unwrap().cuts.is_empty());
    }
}

/// On a host that listens on one address, the devices of the built-in Tailscale all send from it.
#[test]
fn a_tailnet_device_answers_its_own_rate_check() {
    use rubylight_traverse::host::media_source;
    let f = Fixture::new();
    let mut c = f.connection(true);
    c.peer = "127.78.4.5:4096".parse().unwrap();
    let (l, args) = pending(&f);
    assert!(launch(&f.host, &c, &l, &args).is_some());
    let token = {
        let state = f.host.auto_rate.0.lock().unwrap();
        state.job.as_ref().unwrap().offer.token().unwrap()
    };
    let sender = Arc::new(ReplySocket::bind("127.0.0.1:0").unwrap());
    let device = UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = device.local_addr().unwrap();
    let bind = std::net::Ipv4Addr::LOCALHOST;
    let answered = |alias: u32| {
        media_source(bind.into(), alias, from.port());
        let hello = Message::Hello.encode(token);
        receive(&f.host, &sender, &hello, from, None);
        let state = f.host.auto_rate.0.lock().unwrap();
        state.job.as_ref().unwrap().challenge.is_some()
    };
    assert!(!answered(0x7f4e_0406));
    assert!(answered(0x7f4e_0405));
    media_source(bind.into(), 0, from.port());
}
