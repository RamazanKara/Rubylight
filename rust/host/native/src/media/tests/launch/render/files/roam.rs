//! Change the host-visible source without a callback. Neither endpoint
//! learns of the outage through an ICMP error or a QUIC close.
use super::*;
use std::net::SocketAddr;
use tokio::net::UdpSocket;

#[derive(Default)]
struct Line {
    generation: Arc<AtomicUsize>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Line {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Line {
    fn listen(&mut self, host: SocketAddr) -> u16 {
        let local = super::super::super::socket();
        local.set_nonblocking(true).unwrap();
        let port = local.local_addr().unwrap().port();
        let local = Arc::new(UdpSocket::from_std(local).unwrap());
        let generation = self.generation.clone();
        self.task = Some(tokio::spawn(async move {
            let mut mappings = std::collections::HashMap::new();
            let mut replies = tokio::task::JoinSet::new();
            let mut data = vec![0; 65536];
            loop {
                let Ok((n, client)) = local.recv_from(&mut data).await else {
                    continue;
                };
                let path = generation.load(Ordering::Acquire);
                if path == usize::MAX {
                    continue;
                }
                let path = if path == 3 && mappings.contains_key(&(2, client)) {
                    2
                } else {
                    path
                };
                let upstream = match mappings.entry((path, client)) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let socket = Arc::new(
                            UdpSocket::bind(if path == 0 {
                                "127.0.0.1:0"
                            } else {
                                "127.0.0.2:0"
                            })
                            .await
                            .unwrap(),
                        );
                        socket.connect(host).await.unwrap();
                        let (rx, tx, current) = (socket.clone(), local.clone(), generation.clone());
                        replies.spawn(async move {
                            let mut packet = vec![0; 65536];
                            while let Ok(n) = rx.recv(&mut packet).await {
                                let next = current.load(Ordering::Acquire);
                                // The last case loses only pictures. Sound
                                // and QUIC on the previous port keep arriving.
                                if path == next
                                    || path == 2
                                        && next == 3
                                        && n != rubylight_native::wire::datagram::FIRST_DATAGRAM
                                {
                                    let _ = tx.send_to(&packet[..n], client).await;
                                }
                            }
                        });
                        e.insert(socket)
                    }
                };
                let _ = upstream.send(&data[..n]).await;
            }
        }));
        port
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_on_silent_address_and_port_change() {
    let fixture = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let (driver, send) = run.keyboard();
    for path in 1..=3 {
        send.send(true).unwrap();
        driver.waker().unpark();
        until("down before NAT change", WAIT, || {
            poll();
            run.edges().len() == 2 * path - 1
        })
        .await;
        let before = run.link.peer();
        line.generation.store(path, Ordering::Release);
        let video = run.out.video.load(Ordering::Relaxed);
        let audio = run.out.audio.load(Ordering::Relaxed);
        until(
            "both sockets moved in place",
            Duration::from_secs(3),
            || {
                poll();
                run.out.video.load(Ordering::Relaxed) > video + 10
                    && run.out.audio.load(Ordering::Relaxed) > audio + 10
            },
        )
        .await;
        send.send(false).unwrap();
        driver.waker().unpark();
        until("release after NAT change", WAIT, || {
            poll();
            run.edges().len() >= 2 * path
        })
        .await;
        assert_eq!(run.edges(), [true, false].repeat(path));
        assert_ne!(before, run.link.peer());
        assert_eq!(path != 1, before.ip() == run.link.peer().ip());
        run.gaps(match path {
            1 => "silent",
            2 => "port-only",
            _ => "picture port",
        });
        run.retain_last_callback();
        assert_eq!(play.answer().attachment, old);
        assert!(run.link.live());
    }
    drop(driver);
    run.stop().await;
}

impl Running {
    fn retain_last_callback(&self) {
        for t in self.out.callbacks.lock().unwrap().iter_mut() {
            t.drain(..t.len().saturating_sub(1));
        }
    }

    fn gaps(&self, name: &str) -> [u128; 2] {
        let gaps = self.out.callbacks.lock().unwrap().each_ref().map(|times| {
            times
                .windows(2)
                .map(|w| (w[1] - w[0]).as_micros())
                .max()
                .unwrap()
        });
        eprintln!("{name} max callback intervals (picture, sound) us={gaps:?}");
        gaps
    }
    fn signal(&self, last: u8) {
        let play = &self.started.playback.play;
        play.roaming(nightjar_engine::session::RoamingConfig {
            platform_hints: true,
            ..Default::default()
        });
        play.roam_to(Some([127, 0, 0, last].into())).unwrap();
    }
    async fn moving(&self, paused: bool) {
        let video = self.out.video.load(Ordering::Relaxed);
        let audio = self.out.audio.load(Ordering::Relaxed);
        until("media at the second address", WAIT, || {
            self.link.peer().ip() == std::net::IpAddr::from([127, 0, 0, 2])
                && self.out.audio.load(Ordering::Relaxed) > audio + 10
                && (paused || self.out.video.load(Ordering::Relaxed) > video + 10)
        })
        .await;
    }

    fn keyboard(&self) -> (nightjar_native::play::Driver, std::sync::mpsc::Sender<bool>) {
        self.controls(false)
    }
    fn controls(
        &self,
        pad: bool,
    ) -> (nightjar_native::play::Driver, std::sync::mpsc::Sender<bool>) {
        use crate::media::session::input_tests::script;
        self.recorder.record_inputs.store(true, Ordering::Release);
        let (send, receive) = std::sync::mpsc::channel();
        let mut queue = nightjar_gamestream::input::InputQueue::for_events(u32::MAX);
        let driver = self
            .started
            .playback
            .play
            .start_input(move |now, sender| {
                for down in receive.try_iter() {
                    if pad && down {
                        queue
                            .offer_event(nightjar_engine::input::InputEvent::ControllerArrival {
                                number: 0,
                                kind: 2,
                                capabilities: 0,
                                supported_buttons: 0,
                            })
                            .unwrap();
                        queue.offer_event(script(down)[5].clone()).unwrap();
                    }
                    queue.offer_event(script(down)[0].clone()).unwrap();
                }
                queue
                    .poll_into(now, false, sender.offline(), false, sender)
                    .0
            })
            .unwrap()
            .unwrap();
        (driver, send)
    }
    fn edges(&self) -> Vec<bool> {
        self.recorder
            .forwarded_inputs
            .lock()
            .unwrap()
            .iter()
            .filter_map(|input| {
                if let rubylight_wire::input::Input::Keyboard { down, .. } = input {
                    Some(*down)
                } else {
                    None
                }
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_while_holding_a_key_and_while_paused() {
    for pause in [false, true] {
        let fixture = Fixture::new();
        let run = start(&fixture, 1, Output::default()).await;
        let play = &run.started.playback.play;
        let old = play.answer().attachment;
        let media = run.host.service.pipeline.clone().unwrap();
        let mut poll = media.recorded_input(&fixture.host);
        let (driver, send) = run.keyboard();
        send.send(true).unwrap();
        driver.waker().unpark();
        until("key held", WAIT, || {
            poll();
            run.edges() == [true]
        })
        .await;
        if pause {
            play.pause(true);
            until("picture parked", WAIT, || {
                run.link.current().unwrap().paused()
            })
            .await;
        }
        run.signal(2);
        run.moving(pause).await;
        assert_eq!(play.answer().attachment, old);
        assert!(run.link.live());
        if pause {
            assert!(run.link.current().unwrap().paused());
            play.pause(false);
            run.moving(false).await;
        }
        send.send(false).unwrap();
        driver.waker().unpark();
        until("key released", WAIT, || {
            poll();
            run.edges().len() >= 2
        })
        .await;
        assert_eq!(run.edges(), [true, false]);
        run.gaps(if pause { "paused" } else { "signal+held" });
        if !pause {
            run.retain_last_callback();
            let before = run.link.peer();
            let received = run.out.video.load(Ordering::Acquire);
            play.roam_to(None).unwrap();
            until("new ports on the same address", WAIT, || {
                run.link.peer().port() != before.port()
                    && run.out.video.load(Ordering::Acquire) > received + 10
            })
            .await;
            assert_eq!(before.ip(), run.link.peer().ip());
            assert_eq!(old, play.answer().attachment);
            run.gaps("signaled port");
        }
        drop(driver);
        run.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "real outages of 3, 15 and 40 seconds"]
async fn native_stream_roam_after_outage() {
    for seconds in [3, 15, 40] {
        outage(seconds, false).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "PC locks during a 15 second outage"]
async fn native_stream_roam_locked_on_return() {
    outage(15, true).await;
}

async fn outage(seconds: u64, locked: bool) {
    let fixture = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let (driver, send) = run.controls(true);
    let held_reports = || {
        run.recorder
            .forwarded_inputs
            .lock()
            .unwrap()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    rubylight_wire::input::Input::Controller { buttons: 1, .. }
                )
            })
            .count()
    };
    send.send(true).unwrap();
    driver.waker().unpark();
    until("down before cut", WAIT, || {
        poll();
        run.edges() == [true] && held_reports() > 0
    })
    .await;
    let releases = || run.recorder.input_releases.load(Ordering::Acquire);
    let before = releases();
    line.generation.store(usize::MAX, Ordering::Release);
    let cut = Instant::now();
    while cut.elapsed() < Duration::from_secs(seconds) {
        poll();
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    let video = run.out.video.load(Ordering::Relaxed);
    let audio = run.out.audio.load(Ordering::Relaxed);
    assert!(
        releases() > before,
        "the host must release held keys on silence"
    );
    let reports = if locked { 0 } else { held_reports() };
    if locked {
        // The old workers have gone. The new input worker starts on
        // the sign-in desktop, with the original key still down.
        run.recorder.forwarded_inputs.lock().unwrap().clear();
        run.recorder.screen_locked.store(true, Ordering::Release);
    }
    line.generation.store(1, Ordering::Release);
    until(
        "same session after line returns",
        Duration::from_secs(8),
        || {
            poll();
            run.out.video.load(Ordering::Relaxed) > video + 10
                && run.out.audio.load(Ordering::Relaxed) > audio + 10
        },
    )
    .await;
    let returned = play.answer().attachment;
    assert_eq!((old.run, old.session), (returned.run, returned.session));
    eprintln!("outage {seconds}s resumed={}", returned.id != old.id);
    send.send(false).unwrap();
    driver.waker().unpark();
    let mark = Instant::now();
    while mark.elapsed() < Duration::from_millis(250) {
        poll();
        tokio::time::sleep(Duration::from_millis(4)).await;
    }
    let edges = run.edges();
    let restored = held_reports().saturating_sub(reports);
    eprintln!(
        "outage {seconds}s input={edges:?}, restored pad reports={restored}, host release calls={}",
        releases() - before
    );
    if locked {
        assert_ne!(returned.id, old.id);
        assert!(
            run.recorder.forwarded_inputs.lock().unwrap().is_empty(),
            "pre-lock input reached the sign-in desktop"
        );
    } else {
        assert!(restored > 0, "reassert the held pad on an unlocked desktop");
        assert_eq!(
            edges,
            [true, true, false],
            "reassert held state, then release on key up"
        );
    }
    run.gaps("outage");
    drop(driver);
    run.stop().await;
}

impl Running {
    fn upload(&self, size: u64) -> tokio::task::JoinHandle<()> {
        let client = self.client.clone();
        tokio::task::spawn_blocking(move || {
            let reply = client
                .upload_file(
                    "a",
                    &mut std::io::repeat(37),
                    size,
                    &mut |_, _| {},
                    &TransferCancel::new(),
                )
                .unwrap();
            assert_eq!(reply.size, size);
        })
    }
}

/// Same sized file as the unshaped GameStream comparison. The input driver
/// announces focus before any key is pressed and needs host polls throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_while_uploading() {
    upload_across_move(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn bulk_punched_path_moves_while_uploading() {
    upload_across_move(true).await;
}

async fn upload_across_move(punched: bool) {
    const SIZE: u64 = 16_000_000;
    let fixture = Fixture::new();
    let run = start(&fixture, SIZE, Output::default()).await;
    run.started.playback.play.set_punched(punched);
    let old = run.started.playback.play.answer().attachment;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let (driver, send) = run.keyboard();
    let worker = run.upload(SIZE);
    send.send(true).unwrap();
    driver.waker().unpark();
    until("upload in progress", WAIT, || {
        poll();
        run.edges() == [true] && run.uploaded.load(Ordering::Acquire) > 0
    })
    .await;
    assert!(run.uploaded.load(Ordering::Acquire) < SIZE as usize);
    run.retain_last_callback();
    run.signal(2);
    run.moving(false).await;
    send.send(false).unwrap();
    driver.waker().unpark();
    until("upload and key up", Duration::from_secs(30), || {
        poll();
        worker.is_finished() && run.edges().len() >= 2
    })
    .await;
    worker.await.unwrap();
    assert_eq!(run.edges(), [true, false]);
    assert_eq!(run.uploaded.load(Ordering::Acquire), SIZE as usize);
    assert_eq!(old, run.started.playback.play.answer().attachment);
    run.gaps("file+held");
    drop(driver);
    run.stop().await;
}

mod transfer;

/// Relay that can forward client packets from a second address while optionally
/// dropping all host replies on that address (no QUIC PATH_RESPONSE, no Part::Path).
struct DualRelay {
    mode: Arc<AtomicUsize>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for DualRelay {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl DualRelay {
    /// mode 0: bidirectional on `first`, mode 1: one-way on `second` (drops host replies),
    /// mode 2: bidirectional on `second`.
    fn listen(host: SocketAddr, first: &str, second: &str) -> (Self, SocketAddr) {
        let local = super::super::super::socket();
        local.set_nonblocking(true).unwrap();
        let addr = local.local_addr().unwrap();
        let local = Arc::new(UdpSocket::from_std(local).unwrap());
        let mode = Arc::new(AtomicUsize::new(0));
        let current = mode.clone();
        let first = first.to_owned();
        let second = second.to_owned();
        let task = tokio::spawn(async move {
            let a = Arc::new(UdpSocket::bind(first).await.unwrap());
            a.connect(host).await.unwrap();
            let b = Arc::new(UdpSocket::bind(second).await.unwrap());
            b.connect(host).await.unwrap();
            let client_addr: Arc<std::sync::Mutex<Option<SocketAddr>>> = Default::default();
            for (slot, sock, allow_reply) in [(0usize, a.clone(), 0usize), (1, b.clone(), 2)] {
                let (rx, tx, peer_slot, cur) =
                    (sock, local.clone(), client_addr.clone(), current.clone());
                tokio::spawn(async move {
                    let mut packet = vec![0; 65536];
                    while let Ok(n) = rx.recv(&mut packet).await {
                        let m = cur.load(Ordering::Acquire);
                        if (slot == 0 && m == 0) || (slot == 1 && m == allow_reply) {
                            let target = *peer_slot.lock().unwrap();
                            if let Some(target) = target {
                                let _ = tx.send_to(&packet[..n], target).await;
                            }
                        }
                    }
                });
            }
            let mut data = vec![0; 65536];
            loop {
                let Ok((n, client)) = local.recv_from(&mut data).await else {
                    continue;
                };
                *client_addr.lock().unwrap() = Some(client);
                if current.load(Ordering::Acquire) == 0 {
                    let _ = a.send(&data[..n]).await;
                } else {
                    let _ = b.send(&data[..n]).await;
                }
            }
        });
        (
            Self {
                mode,
                task: Some(task),
            },
            addr,
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h1_unvalidated_quic_peer_trusted_in_route() {
    use axum::{Extension, routing::post};
    use butterpollo_stream::tls;
    use rubylight_native::{
        Request,
        wire::{route::RouteRequest, stream::method},
    };
    let fixture = Fixture::new();
    let _client = fixture.client(u32::MAX);
    fixture.host.set_reconnect_fixture(Default::default());
    let seen: Arc<std::sync::Mutex<Vec<SocketAddr>>> = Default::default();
    let record = seen.clone();
    let extra = axum::Router::new().route(
        "/api/native/v1/workstation/apps",
        post(move |Extension(peer): Extension<tls::Connection>| {
            let record = record.clone();
            async move {
                record.lock().unwrap().push(peer.peer);
                "{}"
            }
        }),
    );
    let routes = butterpollo_stream::paired_https::router(fixture.host.clone(), extra);
    let (app, host) = super::super::super::desktop_with(&fixture, routes);
    let (relay, relay_addr) = DualRelay::listen(
        host.endpoint.local_addr().unwrap(),
        "127.0.0.1:0",
        "127.0.0.2:0",
    );
    let peer = super::super::super::Peer::new(&fixture, relay_addr).await;
    let _answer = peer
        .change(method::LAUNCH, 1, super::super::super::launch(app.id()))
        .await;
    let link = host
        .service
        .hub
        .as_ref()
        .unwrap()
        .player(&fixture.host.identity.der)
        .unwrap();
    assert_eq!(link.peer().ip(), std::net::IpAddr::from([127, 0, 0, 1]));

    // Switch relay to one-way spoof on 127.0.0.2 (all replies dropped: zero
    // PATH_RESPONSE and zero Part::Path).
    relay.mode.store(1, Ordering::Release);
    let meta = RouteRequest {
        verb: "POST".into(),
        target: "/api/native/v1/workstation/apps".into(),
        headers: vec![],
        kind: Some("application/json".into()),
        bytes: 2,
    };
    let req = Request {
        method: method::ROUTE,
        operation: 2,
        json: meta.encode().unwrap().into_bytes(),
        body: b"{}".to_vec(),
    };
    let conn = peer.conn.clone();
    let _inflight = tokio::spawn(async move {
        let _ = conn.request(&req, 1 << 20).await;
    });
    until("spoofed route reached handler", WAIT, || {
        !seen.lock().unwrap().is_empty()
    })
    .await;
    let observed = seen.lock().unwrap()[0];
    assert_eq!(
        observed.ip(),
        link.peer().ip(),
        "handler must see the proven peer IP ({}), not unvalidated spoofed QUIC remote ({observed})",
        link.peer()
    );
    drop(peer);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h1_spoofed_packet_does_not_detach_window() {
    use rubylight_native::{Request, wire::stream::method};
    let fixture = Fixture::new();
    let _client = fixture.client(u32::MAX);
    fixture.host.set_reconnect_fixture(Default::default());
    let routes = butterpollo_stream::paired_https::router(
        fixture.host.clone(),
        butterpollo_web::native_api::router(),
    );
    let (app, host) = super::super::super::desktop_with(&fixture, routes);
    let (relay, relay_addr) = DualRelay::listen(
        host.endpoint.local_addr().unwrap(),
        "127.0.0.1:0",
        "127.0.0.2:0",
    );
    let peer = super::super::super::Peer::new(&fixture, relay_addr).await;
    let _answer = peer
        .change(method::LAUNCH, 1, super::super::super::launch(app.id()))
        .await;
    let link = host
        .service
        .hub
        .as_ref()
        .unwrap()
        .player(&fixture.host.identity.der)
        .unwrap();
    let before = crate::media::window::Window::of(&link.connection).unwrap();

    // Send a 1-RTT packet from spoofed 127.0.0.2 so Quinn runs PathData::new.
    relay.mode.store(1, Ordering::Release);
    let conn = peer.conn.clone();
    let spoof_call = tokio::spawn(async move {
        let _ = conn
            .request(
                &Request {
                    method: method::IDENTIFY,
                    json: b"{}".to_vec(),
                    ..Default::default()
                },
                0,
            )
            .await;
    });
    until("Quinn observed spoofed remote", WAIT, || {
        link.connection.remote_address().ip() == std::net::IpAddr::from([127, 0, 0, 2])
    })
    .await;

    // Real client sends next packet from 127.0.0.1 -> Quinn runs PathData::new again.
    relay.mode.store(0, Ordering::Release);
    let reply = peer.call(method::IDENTIFY, 0, serde_json::json!({})).await;
    assert_eq!(reply.status, 200);
    spoof_call.abort();

    let after = crate::media::window::Window::of(&link.connection).unwrap();
    assert!(
        Arc::ptr_eq(&before, &after),
        "spoofed 1-RTT migration detached the Play connection's Window"
    );
    drop(peer);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h1_roam_to_wan_invalidates_inflight_replay_and_push() {
    use axum::{
        Extension,
        http::StatusCode,
        routing::{get, post},
    };
    use butterpollo_stream::{network, tls};
    use rubylight_native::{
        Request,
        push::path,
        wire::{
            datagram as dg,
            record::{State, reason, resource},
            route::RouteRequest,
            stream::{self, method},
        },
    };
    use rubylight_wire::{
        aead_media::StreamRole,
        native_media::{self, Handshake, Zeroizing, connection},
    };

    let fixture = Fixture::new();
    let _client = fixture.client(u32::MAX);
    fixture.host.set_reconnect_fixture(Default::default());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let seen_peers: Arc<std::sync::Mutex<Vec<SocketAddr>>> = Default::default();
    let (enter_hook, wait_hook, record_peers) =
        (entered.clone(), release.clone(), seen_peers.clone());
    let extra = axum::Router::new()
        .route(
            path(resource::SESSION).unwrap(),
            get(|Extension(peer): Extension<tls::Connection>| async move {
                match network::peer_reach(peer.peer) {
                    network::Reach::Pc => (StatusCode::OK, "pc"),
                    network::Reach::Lan => (StatusCode::OK, "lan"),
                    network::Reach::Wan => (StatusCode::OK, "wan"),
                }
            }),
        )
        .route(
            path(resource::GUESTS).unwrap(),
            get(|Extension(peer): Extension<tls::Connection>| async move {
                if network::peer_reach(peer.peer) <= network::Reach::Lan {
                    (StatusCode::OK, "[]")
                } else {
                    (StatusCode::FORBIDDEN, "{}")
                }
            }),
        )
        .route(
            "/api/native/v1/workstation/apps",
            post(
                move |Extension(peer): Extension<tls::Connection>, body: axum::body::Bytes| {
                    let enter = enter_hook.clone();
                    let wait = wait_hook.clone();
                    let record = record_peers.clone();
                    async move {
                        record.lock().unwrap().push(peer.peer);
                        if body.as_ref() == b"wait" {
                            enter.notify_one();
                            wait.notified().await;
                        }
                        if network::peer_reach(peer.peer) <= network::Reach::Lan {
                            (StatusCode::OK, "ok")
                        } else {
                            (StatusCode::FORBIDDEN, "wan")
                        }
                    }
                },
            ),
        );
    let routes = butterpollo_stream::paired_https::router(fixture.host.clone(), extra);
    let (app, host) = super::super::super::desktop_with(&fixture, routes);
    let host_addr = host.endpoint.local_addr().unwrap();

    // Connect directly on 127.0.0.1 with an explicit client endpoint we can rebind
    // to 127.77.1.1 (Reach::Wan) and prove via Part::Path.
    let (ciphers, fastest) = native_media::ciphers();
    let suite = native_media::choose(ciphers, fastest).unwrap();
    let mut offers = super::super::super::hello();
    offers.kinds.push(dg::kind::PATH);
    let mut client_ep = rubylight_native::endpoint(
        std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
        None,
        Arc::new(()),
    )
    .unwrap();
    client_ep.set_default_client_config(
        rubylight_native::client_config(
            crate::identity(&fixture.host).unwrap(),
            Some(&fixture.host.identity.der),
            false,
        )
        .unwrap(),
    );
    let conn = rubylight_native::Connection::new(
        client_ep
            .connect(host_addr, "localhost")
            .unwrap()
            .await
            .unwrap(),
    )
    .unwrap();
    let mut urgent = conn.open(stream::URGENT).await.unwrap();
    let mut raw = vec![];
    assert!(offers.encode_into(&mut raw));
    urgent.write_record(&raw).await.unwrap();
    let host_hello = rubylight_native::wire::hello::HostHello::decode(
        urgent.read_record(&mut raw).await.unwrap(),
    )
    .unwrap();
    let context = Handshake {
        alpn: rubylight_native::wire::ALPN,
        client_leaf: &fixture.host.identity.der,
        host_leaf: &fixture.host.identity.der,
        admitted: true,
        resumed: false,
        suite,
        nonce: &host_hello.nonce,
    }
    .exporter_context()
    .unwrap();
    let mut key = Zeroizing::new([0; 32]);
    conn.export_media(&context, &mut key).unwrap();
    let (sealer, mut opener) = connection(key, suite, StreamRole::Client, host_addr);

    // Launch Play on 127.0.0.1 (Reach::Pc).
    let launch_req = Request {
        method: method::LAUNCH,
        operation: 1,
        json: serde_json::to_vec(&super::super::super::launch(app.id())).unwrap(),
        body: vec![],
    };
    assert_eq!(conn.request(&launch_req, 0).await.unwrap().status, 200);
    let link = host
        .service
        .hub
        .as_ref()
        .unwrap()
        .player(&fixture.host.identity.der)
        .unwrap();
    assert_eq!(network::peer_reach(link.peer()), network::Reach::Pc);

    // Subscribe to SESSION (changes Pc -> Wan) and GUESTS (403 on Wan).
    let sub_req = Request {
        method: method::SUBSCRIBE,
        json: serde_json::json!({"resources": [resource::SESSION, resource::GUESTS]})
            .to_string()
            .into_bytes(),
        ..Default::default()
    };
    assert_eq!(conn.request(&sub_req, 0).await.unwrap().status, 200);
    let mut state_stream = tokio::time::timeout(WAIT, conn.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state_stream.kind(), stream::STATE);
    let mut buf = vec![];
    for expected in [
        (resource::SESSION, &b"pc"[..]),
        (resource::GUESTS, &b"[]"[..]),
    ] {
        let rec = tokio::time::timeout(WAIT, state_stream.read_record(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let Some(State::Changed { resource, json, .. }) = State::decode(rec) else {
            panic!("expected initial Changed");
        };
        assert_eq!((resource, json), expected);
    }

    let make_route = |op: u64, body: &[u8]| {
        let meta = RouteRequest {
            verb: "POST".into(),
            target: "/api/native/v1/workstation/apps".into(),
            headers: vec![],
            kind: Some("application/json".into()),
            bytes: body.len() as u64,
        };
        Request {
            method: method::ROUTE,
            operation: op,
            json: meta.encode().unwrap().into_bytes(),
            body: body.to_vec(),
        }
    };

    // Completed LAN/PC operation 10 succeeds and replays while still on PC.
    let done_req = make_route(10, b"done");
    assert_eq!(conn.request(&done_req, 1 << 20).await.unwrap().status, 200);
    assert_eq!(conn.request(&done_req, 1 << 20).await.unwrap().status, 200);

    // Start in-flight operation 11 on PC and wait until handler is running.
    let wait_req = make_route(11, b"wait");
    let inflight_conn = conn.clone();
    let inflight = tokio::spawn(async move { inflight_conn.request(&wait_req, 1 << 20).await });
    tokio::time::timeout(WAIT, entered.notified())
        .await
        .unwrap();

    // Rebind client QUIC socket to 127.77.1.1 (Reach::Wan) and prove the media path.
    let wan_udp = std::net::UdpSocket::bind("127.77.1.1:0").unwrap();
    let wan_send = wan_udp.try_clone().unwrap();
    let (path_tx, mut path_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
    #[derive(Debug)]
    struct PathSink(tokio::sync::mpsc::Sender<Vec<u8>>);
    impl rubylight_native::Packets for PathSink {
        fn receive(
            &self,
            _: SocketAddr,
            kind: rubylight_native::wire::sort::Packet,
            bytes: &mut [u8],
        ) {
            if kind == rubylight_native::wire::sort::Packet::Ours {
                let _ = self.0.try_send(bytes.to_vec());
            }
        }
    }
    rubylight_native::rebind(&client_ep, wan_udp, Arc::new(PathSink(path_tx))).unwrap();
    let cand = sealer.candidate(host_addr).unwrap();
    let seal_path = |step: dg::Step, token: [u8; 16]| {
        let mut pkt = [0u8; dg::MIN_DATAGRAM + dg::PATH_BYTES];
        let at = dg::HEADER_BYTES + dg::PART_HEAD_BYTES;
        pkt[dg::HEADER_BYTES..at].copy_from_slice(
            &dg::PartHead {
                kind: dg::kind::PATH,
                ..Default::default()
            }
            .encode(),
        );
        pkt[at..at + dg::PATH_BYTES].copy_from_slice(
            &dg::Path {
                step,
                class: dg::Class::Rest,
                token,
            }
            .encode(),
        );
        let mut batch = sealer.claim_for(&cand, 1).unwrap();
        batch.seal(&mut pkt).unwrap();
        pkt
    };
    let probe = seal_path(dg::Step::Probe, [9; 16]);
    wan_send.send_to(&probe, host_addr).unwrap();
    // Ensure Quinn also delivers a packet from 127.77.1.1.
    let id_reply = conn
        .request(
            &Request {
                method: method::IDENTIFY,
                json: b"{}".to_vec(),
                ..Default::default()
            },
            0,
        )
        .await
        .unwrap();
    assert_eq!(id_reply.status, 200);
    let mut challenge_pkt = tokio::time::timeout(WAIT, path_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let opened = opener.open(&mut challenge_pkt).unwrap();
    let Some((_, dg::Part::Path(ch))) = dg::Part::decode(opened.part, dg::Side::Host) else {
        panic!("expected Path Challenge");
    };
    assert_eq!(ch.step, dg::Step::Challenge);
    let confirm = seal_path(dg::Step::Confirm, ch.token);
    wan_send.send_to(&confirm, host_addr).unwrap();
    until("media peer moved to 127.77.1.1 (WAN)", WAIT, || {
        link.peer().ip() == std::net::IpAddr::from([127, 77, 1, 1])
    })
    .await;

    // 1. In-flight PC operation must be cancelled by grant_changed without waiting for release.
    let inflight_result = tokio::time::timeout(Duration::from_secs(2), inflight)
        .await
        .expect("in-flight operation must terminate promptly after roam to WAN")
        .unwrap();
    assert!(
        inflight_result.is_err(),
        "in-flight PC operation must be reset/cancelled on roam to WAN"
    );
    release.notify_one();

    // 2. Cached replay of operation 10 and OPERATION status must both return 403 on WAN.
    assert_eq!(conn.request(&done_req, 1 << 20).await.unwrap().status, 403);
    let status_req = Request {
        method: method::OPERATION,
        operation: 10,
        json: b"{}".to_vec(),
        body: vec![],
    };
    assert_eq!(
        conn.request(&status_req, 1 << 20).await.unwrap().status,
        403
    );

    // 3. Push subscriptions must immediately re-evaluate for WAN (SESSION -> "wan", GUESTS -> Ended).
    let mut saw_wan = false;
    let mut saw_guests_ended = false;
    for _ in 0..4 {
        let rec = tokio::time::timeout(Duration::from_secs(2), state_stream.read_record(&mut buf))
            .await
            .expect("push must re-evaluate promptly after roam")
            .unwrap();
        match State::decode(rec).unwrap() {
            State::Changed {
                resource: resource::SESSION,
                revision: 2,
                json: b"wan",
                ..
            } => saw_wan = true,
            State::SubscriptionEnded {
                resource: resource::GUESTS,
                reason: reason::NO_RIGHT,
            } => saw_guests_ended = true,
            other => panic!("unexpected state record after WAN roam: {other:?}"),
        }
        if saw_wan && saw_guests_ended {
            break;
        }
    }
    assert!(saw_wan && saw_guests_ended);

    drop(urgent);
    drop(conn);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h1_spoof_from_wan_to_pc_cannot_escalate_and_pc_to_wan_narrows() {
    use axum::{Extension, routing::post};
    use butterpollo_stream::{network, tls};
    use rubylight_native::{
        Request,
        wire::{route::RouteRequest, stream::method},
    };
    for (initial, spoof, expected_reach) in [
        ("127.77.1.1:0", "127.0.0.1:0", network::Reach::Wan),
        ("127.0.0.1:0", "127.77.1.1:0", network::Reach::Wan),
    ] {
        let fixture = Fixture::new();
        let _client = fixture.client(u32::MAX);
        fixture.host.set_reconnect_fixture(Default::default());
        let seen: Arc<std::sync::Mutex<Vec<SocketAddr>>> = Default::default();
        let record = seen.clone();
        let extra = axum::Router::new().route(
            "/api/native/v1/workstation/apps",
            post(move |Extension(peer): Extension<tls::Connection>| {
                let record = record.clone();
                async move {
                    record.lock().unwrap().push(peer.peer);
                    "{}"
                }
            }),
        );
        let routes = butterpollo_stream::paired_https::router(fixture.host.clone(), extra);
        let (app, host) = super::super::super::desktop_with(&fixture, routes);
        let (relay, relay_addr) =
            DualRelay::listen(host.endpoint.local_addr().unwrap(), initial, spoof);
        let peer = super::super::super::Peer::new(&fixture, relay_addr).await;
        let _answer = peer
            .change(method::LAUNCH, 1, super::super::super::launch(app.id()))
            .await;

        relay.mode.store(1, Ordering::Release);
        let meta = RouteRequest {
            verb: "POST".into(),
            target: "/api/native/v1/workstation/apps".into(),
            headers: vec![],
            kind: Some("application/json".into()),
            bytes: 2,
        };
        let req = Request {
            method: method::ROUTE,
            operation: 2,
            json: meta.encode().unwrap().into_bytes(),
            body: b"{}".to_vec(),
        };
        let conn = peer.conn.clone();
        let _inflight = tokio::spawn(async move {
            let _ = conn.request(&req, 1 << 20).await;
        });
        until("route reached handler", WAIT, || {
            !seen.lock().unwrap().is_empty()
        })
        .await;
        let observed = seen.lock().unwrap()[0];
        assert_eq!(
            network::peer_reach(observed),
            expected_reach,
            "initial={initial} spoof={spoof} saw {observed}"
        );
        drop(peer);
        host.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h2_released_key_during_outage_is_not_repressed() {
    let fixture = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let (driver, send) = run.keyboard();

    send.send(true).unwrap();
    driver.waker().unpark();
    until("key held before outage", WAIT, || {
        poll();
        run.edges() == [true]
    })
    .await;

    let before_releases = run.recorder.input_releases.load(Ordering::Acquire);
    line.generation.store(usize::MAX, Ordering::Release);
    let cut = Instant::now();
    while cut.elapsed() < Duration::from_millis(1300) {
        poll();
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    assert!(
        run.recorder.input_releases.load(Ordering::Acquire) > before_releases,
        "host must release held keys on 1 s silence"
    );

    // Player releases the key while the line is still cut.
    send.send(false).unwrap();
    driver.waker().unpark();
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Line returns on path 1; the already-released key must NEVER be pressed again.
    let video = run.out.video.load(Ordering::Relaxed);
    line.generation.store(1, Ordering::Release);
    until("media returned", WAIT, || {
        poll();
        run.out.video.load(Ordering::Relaxed) > video + 5
    })
    .await;
    let settle = Instant::now();
    while settle.elapsed() < Duration::from_millis(250) {
        poll();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        run.edges(),
        [true],
        "key released during outage must not be re-pressed on return"
    );
    drop(driver);
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_h2_outage_drops_queued_events_and_restores_only_held_controls() {
    use nightjar_engine::input::InputEvent as E;
    use rubylight_wire::input::Input;

    let fixture = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    run.recorder.record_inputs.store(true, Ordering::Release);
    let (send, receive) = std::sync::mpsc::channel::<E>();
    let mut queue = nightjar_gamestream::input::InputQueue::for_events(u32::MAX);
    let driver = run
        .started
        .playback
        .play
        .start_input(move |now, sender| {
            for event in receive.try_iter() {
                queue.offer_event(event).unwrap();
            }
            queue
                .poll_into(now, false, sender.offline(), false, sender)
                .0
        })
        .unwrap()
        .unwrap();

    // Hold key A (0x41) and mouse button 1 before the cut.
    send.send(E::Keyboard {
        key_code: 0x8041,
        down: true,
        modifiers: 0,
        flags: 0,
    })
    .unwrap();
    send.send(E::MouseButton {
        button: 1,
        down: true,
    })
    .unwrap();
    driver.waker().unpark();
    until("initial held controls reached host", WAIT, || {
        poll();
        let events = run.recorder.forwarded_inputs.lock().unwrap();
        events.iter().any(|e| {
            matches!(
                e,
                Input::Keyboard {
                    key: 0x41,
                    down: true,
                    ..
                }
            )
        }) && events.iter().any(|e| {
            matches!(
                e,
                Input::MouseButton {
                    button: 1,
                    down: true
                }
            )
        })
    })
    .await;

    let before_releases = run.recorder.input_releases.load(Ordering::Acquire);
    line.generation.store(usize::MAX, Ordering::Release);
    let cut = Instant::now();
    while cut.elapsed() < Duration::from_millis(1300) {
        poll();
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    assert!(run.recorder.input_releases.load(Ordering::Acquire) > before_releases);
    run.recorder.forwarded_inputs.lock().unwrap().clear();

    // During the outage: release A and mouse button 1, tap B, scroll, move, paste text,
    // and press+hold C (0x43).
    for ev in [
        E::Keyboard {
            key_code: 0x8041,
            down: false,
            modifiers: 0,
            flags: 0,
        },
        E::MouseButton {
            button: 1,
            down: false,
        },
        E::Keyboard {
            key_code: 0x8042,
            down: true,
            modifiers: 0,
            flags: 0,
        },
        E::Keyboard {
            key_code: 0x8042,
            down: false,
            modifiers: 0,
            flags: 0,
        },
        E::Scroll { amount: 120 },
        E::MouseMove { dx: 40, dy: -15 },
        E::Text(b"stale outage text".to_vec()),
        E::Keyboard {
            key_code: 0x8043,
            down: true,
            modifiers: 0,
            flags: 0,
        },
    ] {
        send.send(ev).unwrap();
    }
    driver.waker().unpark();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let video = run.out.video.load(Ordering::Relaxed);
    line.generation.store(1, Ordering::Release);
    until("still-held C restored after outage", WAIT, || {
        poll();
        run.out.video.load(Ordering::Relaxed) > video + 5
            && run
                .recorder
                .forwarded_inputs
                .lock()
                .unwrap()
                .iter()
                .any(|e| {
                    matches!(
                        e,
                        Input::Keyboard {
                            key: 0x43,
                            down: true,
                            ..
                        }
                    )
                })
    })
    .await;
    let settle = Instant::now();
    while settle.elapsed() < Duration::from_millis(200) {
        poll();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let after = run.recorder.forwarded_inputs.lock().unwrap().clone();
    assert!(
        !after.iter().any(|e| matches!(
            e,
            Input::Keyboard {
                key: 0x41 | 0x42,
                ..
            } | Input::MouseButton { .. }
                | Input::Scroll { .. }
                | Input::Relative { .. }
                | Input::Text(_)
        )),
        "released or queued outage events must not replay after return: {after:?}"
    );

    drop(driver);
    run.stop().await;
}

async fn outage_security_event(user_switch: bool) {
    let fixture = Fixture::new();
    fixture
        .host
        .config
        .write()
        .unwrap()
        .values
        .insert("ping_timeout".into(), "1000".into());
    let mut line = Line::default();
    let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    let media = run.host.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let (driver, send) = run.controls(true);
    let held_reports = || {
        run.recorder
            .forwarded_inputs
            .lock()
            .unwrap()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    rubylight_wire::input::Input::Controller { buttons: 1, .. }
                )
            })
            .count()
    };

    send.send(true).unwrap();
    driver.waker().unpark();
    until("key and pad held before cut", WAIT, || {
        poll();
        run.edges() == [true] && held_reports() > 0
    })
    .await;

    let releases = || run.recorder.input_releases.load(Ordering::Acquire);
    let before = releases();
    line.generation.store(usize::MAX, Ordering::Release);
    let cut = Instant::now();
    until(
        "workers released into Entry::Lost",
        Duration::from_secs(4),
        || {
            poll();
            fixture.host.sessions.lock().unwrap().idle()
        },
    )
    .await;
    assert!(
        releases() > before,
        "host must release held input on silence"
    );

    // PC locks+unlocks or switches user and returns while the session is in Entry::Lost.
    if user_switch {
        run.recorder
            .session_disconnected
            .store(true, Ordering::Release);
    } else {
        run.recorder.screen_locked.store(true, Ordering::Release);
    }
    let event_wait = Instant::now();
    while event_wait.elapsed() < Duration::from_millis(400) {
        poll();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if user_switch {
        run.recorder
            .session_disconnected
            .store(false, Ordering::Release);
    } else {
        run.recorder.screen_locked.store(false, Ordering::Release);
    }
    run.recorder.forwarded_inputs.lock().unwrap().clear();

    // Keep line cut past Nightjar's ~3.65 s migrate window so it reconnects via RESUME.
    while cut.elapsed() < Duration::from_millis(4300) {
        poll();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let video = run.out.video.load(Ordering::Relaxed);
    let audio = run.out.audio.load(Ordering::Relaxed);
    line.generation.store(1, Ordering::Release);
    until(
        "session resumed after outage security event",
        Duration::from_secs(8),
        || {
            poll();
            run.out.video.load(Ordering::Relaxed) > video + 10
                && run.out.audio.load(Ordering::Relaxed) > audio + 10
        },
    )
    .await;
    let returned = play.answer().attachment;
    assert_eq!((old.run, old.session), (returned.run, returned.session));
    assert_ne!(returned.id, old.id, "must recover through RESUME");

    let mark = Instant::now();
    while mark.elapsed() < Duration::from_millis(250) {
        poll();
        tokio::time::sleep(Duration::from_millis(4)).await;
    }
    assert!(
        run.recorder.forwarded_inputs.lock().unwrap().is_empty(),
        "pre-outage held key/pad must not replay after {} during outage: {:?}",
        if user_switch {
            "user switch"
        } else {
            "lock+unlock"
        },
        *run.recorder.forwarded_inputs.lock().unwrap()
    );
    drop(driver);
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_m5_lock_unlock_during_outage_revokes_saved_lease() {
    outage_security_event(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_m5_user_switch_during_outage_revokes_saved_lease() {
    outage_security_event(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_l2_plan_bitrate_survives_roam() {
    let fixture = Fixture::new();
    let run = start(&fixture, 1, Output::default()).await;
    let play = &run.started.playback.play;
    let mut plan = play.answer().plan;
    plan.pictures[0].bitrate_kbps = 4_000;
    let active = run.link.current().unwrap();
    let revised = active
        .revise(
            &run.link,
            rubylight_native_api::stream::PlanRequest {
                attachment: play.answer().attachment,
                plan,
            },
        )
        .ok()
        .unwrap();
    assert_eq!(revised.plan.pictures[0].bitrate_kbps, 4_000);
    assert_eq!(run.link.output.configured_bitrate_kbps(), Some(4_000));
    assert_eq!(run.link.output.report_max_kbps(), Some(4_000));
    run.signal(2);
    run.moving(false).await;
    assert_eq!(
        run.link.output.configured_bitrate_kbps(),
        Some(4_000),
        "PLAN bitrate must survive roaming instead of reverting to initial launch bitrate"
    );
    assert_eq!(
        run.link.output.report_max_kbps(),
        Some(4_000),
        "rebuilt Reports after roaming must keep the PLAN-revised bitrate ceiling"
    );
    run.stop().await;
}

#[derive(Default)]
struct Relay {
    blocked: Arc<std::sync::atomic::AtomicU8>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Relay {
    fn listen(&mut self, host: SocketAddr) -> u16 {
        let local = super::super::super::socket();
        local.set_nonblocking(true).unwrap();
        let port = local.local_addr().unwrap().port();
        let local = Arc::new(UdpSocket::from_std(local).unwrap());
        let blocked = self.blocked.clone();
        self.task = Some(tokio::spawn(async move {
            let mut mappings = std::collections::HashMap::new();
            let mut replies = tokio::task::JoinSet::new();
            let mut data = vec![0; 65536];
            loop {
                let Ok((n, client)) = local.recv_from(&mut data).await else {
                    continue;
                };
                let bit = match client.ip() {
                    std::net::IpAddr::V4(ip) if ip.octets()[3] < 8 => 1u8 << ip.octets()[3],
                    _ => 0,
                };
                if blocked.load(Ordering::Acquire) & bit != 0 {
                    continue;
                }
                let upstream = match mappings.entry(client) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let socket = Arc::new(
                            UdpSocket::bind(SocketAddr::new(client.ip(), 0))
                                .await
                                .unwrap(),
                        );
                        socket.connect(host).await.unwrap();
                        let (rx, tx, mask) = (socket.clone(), local.clone(), blocked.clone());
                        replies.spawn(async move {
                            let mut packet = vec![0; 65536];
                            while let Ok(n) = rx.recv(&mut packet).await {
                                if mask.load(Ordering::Acquire) & bit == 0 {
                                    let _ = tx.send_to(&packet[..n], client).await;
                                }
                            }
                        });
                        e.insert(socket)
                    }
                };
                let _ = upstream.send(&data[..n]).await;
            }
        }));
        port
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_m4_metered_hold_keeps_healthy_stream() {
    use nightjar_engine::session::{NetworkHint, RoamingConfig, roam_types::RoamEvent};
    let fixture = Fixture::new();
    let mut relay = Relay::default();
    relay.blocked.store(1 << 2, Ordering::Release);
    let run = start_on(&fixture, 1, Output::default(), |addr| relay.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    play.roaming(RoamingConfig {
        enabled: true,
        metered: false,
        platform_hints: true,
    });
    // Hold A quiet briefly so no packet arrives between roam start and the
    // metered hint, ensuring restore does not depend on old_heard.
    relay.blocked.store((1 << 1) | (1 << 2), Ordering::Release);
    tokio::time::sleep(Duration::from_millis(40)).await;
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    until("roam started", WAIT, || {
        run.out
            .roam_events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, RoamEvent::Started { .. }))
    })
    .await;
    play.network_changed(NetworkHint { metered: true });
    tokio::time::sleep(Duration::from_millis(50)).await;
    relay.blocked.store(1 << 2, Ordering::Release);
    let video = run.out.video.load(Ordering::Relaxed);
    let audio = run.out.audio.load(Ordering::Relaxed);
    until("healthy stream kept after metered hold", WAIT, || {
        run.out.video.load(Ordering::Relaxed) >= video + 10
            && run.out.audio.load(Ordering::Relaxed) >= audio + 10
    })
    .await;
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());
    let events = run.out.roam_events.lock().unwrap().clone();
    assert!(
        !events.iter().any(|e| matches!(e, RoamEvent::Failed { .. })),
        "metered hold emitted RoamEvent::Failed: {events:?}"
    );
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_m4_a_b_a_and_a_b_c_a_keep_healthy_stream() {
    use nightjar_engine::session::roam_types::RoamEvent;
    let fixture = Fixture::new();
    let mut relay = Relay::default();
    relay.blocked.store((1 << 2) | (1 << 3), Ordering::Release);
    let run = start_on(&fixture, 1, Output::default(), |addr| relay.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;

    // A -> B -> A must return immediately without stalling for the 3 s timeout.
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let back = Instant::now();
    play.network_changed(Default::default());
    until(
        "A-B-A returned promptly",
        Duration::from_millis(800),
        || {
            run.out
                .roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert!(
        back.elapsed() < Duration::from_millis(800),
        "A-B-A stalled for {:?}",
        back.elapsed()
    );
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());

    // A -> B -> C -> A must also return promptly without stalling 3 s.
    run.out.roam_events.lock().unwrap().clear();
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    play.roam_to(Some([127, 0, 0, 3].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let back_abc = Instant::now();
    play.roam_to(Some([127, 0, 0, 1].into())).unwrap();
    until(
        "A-B-C-A returned promptly",
        Duration::from_millis(800),
        || {
            run.out
                .roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert!(
        back_abc.elapsed() < Duration::from_millis(800),
        "A-B-C-A stalled for {:?}",
        back_abc.elapsed()
    );
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());

    // A -> B -> C timeout must keep A receiving so old_heard restores A.
    run.out.roam_events.lock().unwrap().clear();
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    play.roam_to(Some([127, 0, 0, 3].into())).unwrap();
    until(
        "A-B-C timeout restored healthy A",
        Duration::from_secs(5),
        || {
            run.out
                .roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());
    let events = run.out.roam_events.lock().unwrap().clone();
    assert!(
        !events.iter().any(|e| matches!(e, RoamEvent::Failed { .. })),
        "A-B-C timeout failed instead of restoring A: {events:?}"
    );
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_m4_microphone_only_restores_old_path() {
    use butterpollo_session::state::LAUNCH_APPS;
    use nightjar_engine::session::roam_types::RoamEvent;
    use rubylight_native_api::stream::{Launch, Plan};

    let fixture = Fixture::new();
    let client = fixture.client(LAUNCH_APPS);
    let recorder = Arc::new(reconnect_harness::Fixture::default());
    fixture.host.set_reconnect_fixture(recorder);
    let (_app, listener) = desktop(&fixture);
    let mut relay = Relay::default();
    relay.blocked.store(1 << 2, Ordering::Release);
    let port = relay.listen(listener.endpoint.local_addr().unwrap());
    let id = &fixture.host.identity;
    let device = ClientIdentity::from_pem(client.uuid, &id.certificate, &id.private_pem).unwrap();
    let pc = Client::<()>::new("127.0.0.1", port + 5, Arc::new(device))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(id.der.clone()));
    fixture.host.current_app.lock().unwrap().take();
    let launch = Launch {
        plan: Plan {
            microphone: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let play = tokio::task::spawn_blocking(move || Play::start(&pc, launch))
        .await
        .unwrap()
        .unwrap();
    let out = Output::default();
    let shared = Arc::new(Shared::new(Arc::new(out.clone()), false, false));
    assert!(
        play.start_microphone(SessionConfig::default().stream, &shared)
            .is_some()
    );
    shared.started();
    let link = listener
        .service
        .hub
        .as_ref()
        .unwrap()
        .player(&id.der)
        .unwrap();
    let old = play.answer().attachment;
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    until(
        "microphone-only restored old path",
        Duration::from_secs(5),
        || {
            out.roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert_eq!(play.answer().attachment, old);
    assert!(link.live());
    let events = out.roam_events.lock().unwrap().clone();
    assert!(
        !events.iter().any(|e| matches!(e, RoamEvent::Failed { .. })),
        "microphone-only roam failed instead of restoring A: {events:?}"
    );
    tokio::task::spawn_blocking(move || drop(play))
        .await
        .unwrap();
    listener.shutdown().await;
}

struct LossyRelay {
    blocked: Arc<std::sync::atomic::AtomicU8>,
    loss_pct: u64,
    delay_ms: u64,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for LossyRelay {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl LossyRelay {
    fn new(loss_pct: u64, delay_ms: u64) -> Self {
        Self {
            blocked: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            loss_pct,
            delay_ms,
            task: None,
        }
    }

    fn listen(&mut self, host: SocketAddr) -> u16 {
        let local = super::super::super::socket();
        local.set_nonblocking(true).unwrap();
        let port = local.local_addr().unwrap().port();
        let local = Arc::new(UdpSocket::from_std(local).unwrap());
        let blocked = self.blocked.clone();
        let loss_pct = self.loss_pct;
        let delay = Duration::from_millis(self.delay_ms);
        self.task = Some(tokio::spawn(async move {
            let mut rng = 0x9e37_79b9_7f4a_7c15u64;
            let mut drop_packet = || -> bool {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                loss_pct > 0 && (rng % 100) < loss_pct
            };
            let (up_tx, mut up_rx) =
                tokio::sync::mpsc::channel::<(tokio::time::Instant, Arc<UdpSocket>, Vec<u8>)>(256);
            let (down_tx, mut down_rx) =
                tokio::sync::mpsc::channel::<(tokio::time::Instant, SocketAddr, Vec<u8>)>(256);
            let mut workers = tokio::task::JoinSet::new();
            workers.spawn(async move {
                while let Some((due, sock, bytes)) = up_rx.recv().await {
                    let now = tokio::time::Instant::now();
                    if due > now {
                        tokio::time::sleep_until(due).await;
                    }
                    let _ = sock.send(&bytes).await;
                }
            });
            let local_tx = local.clone();
            workers.spawn(async move {
                while let Some((due, client, bytes)) = down_rx.recv().await {
                    let now = tokio::time::Instant::now();
                    if due > now {
                        tokio::time::sleep_until(due).await;
                    }
                    let _ = local_tx.send_to(&bytes, client).await;
                }
            });

            let mut mappings = std::collections::HashMap::new();
            let mut data = vec![0; 65536];
            loop {
                let Ok((n, client)) = local.recv_from(&mut data).await else {
                    continue;
                };
                let bit = match client.ip() {
                    std::net::IpAddr::V4(ip) if ip.octets()[3] < 8 => 1u8 << ip.octets()[3],
                    _ => 0,
                };
                if blocked.load(Ordering::Acquire) & bit != 0 || drop_packet() {
                    continue;
                }
                let upstream = match mappings.entry(client) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let socket = Arc::new(
                            UdpSocket::bind(SocketAddr::new(client.ip(), 0))
                                .await
                                .unwrap(),
                        );
                        socket.connect(host).await.unwrap();
                        let (rx, tx, mask) = (socket.clone(), down_tx.clone(), blocked.clone());
                        let mut rev_rng =
                            0xd1b5_4a32_d192_ed03u64 ^ u64::from(client.port()).wrapping_mul(17);
                        workers.spawn(async move {
                            let mut packet = vec![0; 65536];
                            while let Ok(n) = rx.recv(&mut packet).await {
                                if mask.load(Ordering::Acquire) & bit != 0 {
                                    continue;
                                }
                                rev_rng ^= rev_rng << 13;
                                rev_rng ^= rev_rng >> 7;
                                rev_rng ^= rev_rng << 17;
                                if loss_pct > 0 && (rev_rng % 100) < loss_pct {
                                    continue;
                                }
                                let _ = tx.try_send((
                                    tokio::time::Instant::now() + delay,
                                    client,
                                    packet[..n].to_vec(),
                                ));
                            }
                        });
                        e.insert(socket)
                    }
                };
                let _ = up_tx.try_send((
                    tokio::time::Instant::now() + delay,
                    upstream.clone(),
                    data[..n].to_vec(),
                ));
            }
        }));
        port
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_twenty_quick_flips_on_lossy_line() {
    use nightjar_engine::session::{RoamingConfig, roam_types::RoamEvent};
    let fixture = Fixture::new();
    let mut relay = LossyRelay::new(5, 4);
    let run = start_on(&fixture, 1, Output::default(), |addr| relay.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    play.roaming(RoamingConfig {
        enabled: true,
        metered: false,
        platform_hints: true,
    });

    // 12 rapid burst flips (15 ms apart) across four addresses on a 5%-loss line.
    let burst = [2u8, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4, 2];
    for octet in burst {
        play.roam_to(Some([127, 0, 0, octet].into())).unwrap();
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    until(
        "settled on .2 after 12 rapid flips",
        Duration::from_secs(6),
        || {
            run.link.peer().ip() == std::net::IpAddr::from([127, 0, 0, 2])
                && matches!(
                    run.out.roam_events.lock().unwrap().last(),
                    Some(RoamEvent::Roamed { .. } | RoamEvent::Unneeded { .. })
                )
        },
    )
    .await;

    // Followed by 8 sequential completed flips on the same lossy line (20 flips total).
    let sequential = [3u8, 4, 1, 2, 3, 4, 1, 2];
    for octet in sequential {
        let target = std::net::IpAddr::from([127, 0, 0, octet]);
        let roamed_before = run
            .out
            .roam_events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, RoamEvent::Roamed { .. }))
            .count();
        play.roam_to(Some(target)).unwrap();
        until(
            "completed sequential lossy flip",
            Duration::from_secs(6),
            || {
                run.link.peer().ip() == target
                    && run
                        .out
                        .roam_events
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|e| matches!(e, RoamEvent::Roamed { .. }))
                        .count()
                        > roamed_before
            },
        )
        .await;
    }

    let video = run.out.video.load(Ordering::Relaxed);
    let audio = run.out.audio.load(Ordering::Relaxed);
    until("media flowing after 20 lossy flips", WAIT, || {
        run.out.video.load(Ordering::Relaxed) >= video + 10
            && run.out.audio.load(Ordering::Relaxed) >= audio + 10
    })
    .await;
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());
    let events = run.out.roam_events.lock().unwrap().clone();
    assert!(
        !events.iter().any(|e| matches!(e, RoamEvent::Failed { .. })),
        "20 quick flips on lossy line emitted RoamEvent::Failed: {events:?}"
    );
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_stream_roam_a_b_c_a_on_lossy_line() {
    use nightjar_engine::session::{RoamingConfig, roam_types::RoamEvent};
    let fixture = Fixture::new();
    let mut relay = LossyRelay::new(5, 4);
    relay.blocked.store((1 << 2) | (1 << 3), Ordering::Release);
    let run = start_on(&fixture, 1, Output::default(), |addr| relay.listen(addr)).await;
    let play = &run.started.playback.play;
    let old = play.answer().attachment;
    play.roaming(RoamingConfig {
        enabled: true,
        metered: false,
        platform_hints: true,
    });

    // A -> B (blackholed) -> C (blackholed) -> A (lossy healthy) returns promptly.
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    play.roam_to(Some([127, 0, 0, 3].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let back = Instant::now();
    play.roam_to(Some([127, 0, 0, 1].into())).unwrap();
    until(
        "A-B-C-A returned promptly on lossy line",
        Duration::from_secs(1),
        || {
            run.out
                .roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert!(
        back.elapsed() < Duration::from_secs(1),
        "A-B-C-A stalled for {:?}",
        back.elapsed()
    );
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());

    // A -> B -> C timeout keeps lossy A receiving and restores A cleanly.
    run.out.roam_events.lock().unwrap().clear();
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    play.roam_to(Some([127, 0, 0, 3].into())).unwrap();
    until(
        "A-B-C timeout restored lossy A",
        Duration::from_secs(6),
        || {
            run.out
                .roam_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RoamEvent::Unneeded { .. }))
        },
    )
    .await;
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());

    // Unblock B and confirm in-place roaming still succeeds after the failed flips.
    relay.blocked.store(0, Ordering::Release);
    play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
    run.moving(false).await;
    assert_eq!(play.answer().attachment, old);
    assert!(run.link.live());
    let events = run.out.roam_events.lock().unwrap().clone();
    assert!(
        !events.iter().any(|e| matches!(e, RoamEvent::Failed { .. })),
        "A-B-C-A on lossy line emitted RoamEvent::Failed: {events:?}"
    );
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn bulk_play_child_requires_proven_ip_on_attach_and_during_transfer() {
    use rubylight_native::{
        Connection, Request,
        file::Response,
        quinn::{ConnectionError, ReadError},
        wire::{
            route::RouteRequest,
            stream::{close, method},
        },
    };
    let fixture = Fixture::new();
    let _client = fixture.client(u32::MAX);
    fixture.host.set_reconnect_fixture(Default::default());
    let routes = butterpollo_stream::paired_https::router(
        fixture.host.clone(),
        axum::Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(|body: axum::body::Body| async move {
                let _ = axum::body::to_bytes(body, 1 << 20).await;
            }),
        ),
    );
    let (app, host) = super::super::super::desktop_with(&fixture, routes);
    let host_addr = host.endpoint.local_addr().unwrap();
    let (parent_relay, parent_addr) = DualRelay::listen(host_addr, "127.0.0.1:0", "127.0.0.2:0");
    let peer = super::super::super::Peer::new(&fixture, parent_addr).await;
    let _answer = peer
        .change(method::LAUNCH, 1, super::super::super::launch(app.id()))
        .await;
    let link = host
        .service
        .hub
        .as_ref()
        .unwrap()
        .player(&fixture.host.identity.der)
        .unwrap();
    assert_eq!(link.peer().ip(), std::net::IpAddr::from([127, 0, 0, 1]));

    let dial = |bind: &str| {
        let mut ep = rubylight_native::endpoint(
            std::net::UdpSocket::bind(bind).unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap();
        ep.set_default_client_config(
            rubylight_native::client_config(
                crate::identity(&fixture.host).unwrap(),
                Some(&fixture.host.identity.der),
                false,
            )
            .unwrap(),
        );
        ep
    };

    // 1. Shift parent QUIC remote address to unproven 127.0.0.2 via one-way
    // spoof (media proof stays on 127.0.0.1). A child from 127.0.0.2 must be
    // rejected because Parents::attach binds to the proven link.peer().
    parent_relay.mode.store(1, Ordering::Release);
    let req = Request {
        method: method::IDENTIFY,
        operation: 2,
        json: b"{}".to_vec(),
        body: vec![],
    };
    let pconn = peer.conn.clone();
    let _spoof = tokio::spawn(async move {
        let _ = pconn.request(&req, 4096).await;
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(link.peer().ip(), std::net::IpAddr::from([127, 0, 0, 1]));
    let unproven = dial("127.0.0.2:0");
    let bad_child = Connection::new(
        unproven
            .connect(host_addr, "localhost")
            .unwrap()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(
        bad_child
            .bind_bulk(&peer.conn, host.service.run)
            .await
            .is_err(),
        "Play bulk child from unproven IP must be rejected even when parent QUIC peer drifted"
    );

    // 2. Restore parent on proven 127.0.0.1, attach a valid child through a
    // second DualRelay, then move ONLY the child to unproven 127.0.0.2.
    parent_relay.mode.store(0, Ordering::Release);
    let (child_relay, child_addr) = DualRelay::listen(host_addr, "127.0.0.1:0", "127.0.0.2:0");
    let ep = dial("127.0.0.1:0");
    let child_conn =
        Connection::new(ep.connect(child_addr, "localhost").unwrap().await.unwrap()).unwrap();
    let _urgent = child_conn
        .bind_bulk(&peer.conn, host.service.run)
        .await
        .unwrap();
    let mut file = child_conn
        .file(&RouteRequest {
            verb: "POST".into(),
            target: "/api/native/v1/files".into(),
            bytes: 4096,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Credit(_)
    ));

    // Move the child to unproven 127.0.0.2 while Play stays proven on 127.0.0.1.
    child_relay.mode.store(2, Ordering::Release);
    let _ = file.write(&[7; 32]).await;
    let err = tokio::time::timeout(Duration::from_secs(3), file.response())
        .await
        .expect("unproven child IP must terminate transfer")
        .err()
        .expect("transfer must fail when bulk child leaves proven Play IP");
    let code = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<ReadError>())
        .and_then(|e| match e {
            ReadError::Reset(code) => Some(code.into_inner()),
            ReadError::ConnectionLost(ConnectionError::ApplicationClosed(c)) => {
                Some(c.error_code.into_inner())
            }
            _ => None,
        });
    assert_eq!(
        code,
        Some(u64::from(close::AGAIN)),
        "bulk child drifting off proven Play IP must close with AGAIN, got {err:?}"
    );
    tokio::time::timeout(Duration::from_secs(2), child_conn.closed())
        .await
        .unwrap();
    drop(peer);
    host.shutdown().await;
}
