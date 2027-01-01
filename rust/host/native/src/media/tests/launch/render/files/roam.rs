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
                let (n, client) = local.recv_from(&mut data).await.unwrap();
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

    fn gaps(&self, name: &str) {
        let gaps = self.out.callbacks.lock().unwrap().each_ref().map(|times| {
            times
                .windows(2)
                .map(|w| (w[1] - w[0]).as_micros())
                .max()
                .unwrap()
        });
        eprintln!("{name} max callback intervals (picture, sound) us={gaps:?}");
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
                queue.poll_into(now, false, false, false, sender).0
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
    const SIZE: u64 = 16_000_000;
    let fixture = Fixture::new();
    let run = start(&fixture, SIZE, Output::default()).await;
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

/// Start with MTU 1500 on loopback. Shape traffic to and from .2 in a
/// private namespace (20 Mbit/s each way, 30 ms each way, MTU 1280).
/// Count bytes at the PC, independent of flow-control credit and buffering.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "isolated shaped loopback, run alone after joining the upload credit window"]
async fn native_stream_roam_with_upload() {
    assert_eq!(std::env::var("RUBYLIGHT_LINE_MBPS").as_deref(), Ok("20"));
    const SIZE: u64 = 500_000_000;
    for upload in [false, true] {
        let fixture = Fixture::new();
        let run = start(&fixture, SIZE, Output::default()).await;
        let old = run.started.playback.play.answer().attachment;
        let read = || run.uploaded.load(Ordering::Acquire);
        let media = run.host.service.pipeline.clone().unwrap();
        let mut poll = media.recorded_input(&fixture.host);
        let (driver, send) = run.keyboard();
        let worker = upload.then(|| run.upload(SIZE));
        // Leave at least 8 seconds of data for the slow leg. Finish the
        // actual upload, including its response, before tearing down Play.
        if upload {
            let mut at = Instant::now();
            until("fast upload", Duration::from_secs(120), || {
                if at.elapsed() >= Duration::from_secs(5) {
                    eprintln!("fast leg bytes={}", read());
                    at = Instant::now();
                }
                // In the fixture this is the control worker, including
                // acknowledgement of the input driver's initial focus.
                poll();
                assert!(
                    !worker.as_ref().unwrap().is_finished(),
                    "upload stopped before the change at {} bytes",
                    read()
                );
                read() >= 470_000_000
            })
            .await;
        }
        run.retain_last_callback();
        let start = Instant::now();
        let mut n = read();
        eprintln!("upload={upload} switch after {n} bytes");
        run.signal(2);
        let mut recovered = false;
        for i in 0..8 {
            let down = i % 2 == 0;
            send.send(down).unwrap();
            driver.waker().unpark();
            let sent = Instant::now();
            let mut applied = None;
            while start.elapsed() < Duration::from_millis(500 * (i + 1)) {
                poll();
                if applied.is_none() && run.edges().len() > i as usize {
                    applied = Some(sent.elapsed().as_millis());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            eprintln!("input edge {i} applied in ms={applied:?}");
            let now = read();
            let rate = (now - n) as f64 * 16e-6;
            n = now;
            eprintln!(
                "upload={upload} t={} ms file={rate:.3} Mbit/s edges={:?}",
                (i + 1) * 500,
                run.edges()
            );
            // The first sample can include bytes already in flight
            // on the fast link. Use complete slow-link intervals.
            if (1..6).contains(&i) && rate >= 14.0 {
                recovered = true;
            }
        }
        run.gaps(if upload { "upload" } else { "idle" });
        poll();
        assert_eq!(run.started.playback.play.answer().attachment, old);
        assert!(run.link.live());
        assert_eq!(
            run.edges(),
            [true, false, true, false, true, false, true, false]
        );
        if let Some(worker) = worker {
            // Complete the file even on a failed speed check without
            // waiting for the remainder on a stalled or very slow line.
            if !recovered {
                run.signal(1);
            }
            until("complete response", Duration::from_secs(90), || {
                poll();
                worker.is_finished()
            })
            .await;
            worker.await.unwrap();
            assert_eq!(read(), SIZE as usize);
            assert!(recovered, "did not reach 70% in three seconds");
        }
        drop(driver);
        run.stop().await;
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn review_l2_plan_bitrate_survives_roam() {
    use rubylight_native_api::stream::PlanRequest;
    let fixture = Fixture::new();
    let run = start(&fixture, 1, Output::default()).await;
    let active = run.link.current().unwrap();
    let mut plan = run.started.playback.play.answer().plan;
    let initial = plan.pictures[0].bitrate_kbps;
    let target = (initial / 2).max(1000);
    assert_ne!(target, initial);
    plan.pictures[0].bitrate_kbps = target;
    let revised = active
        .revise(
            &run.link,
            PlanRequest {
                attachment: run.started.playback.play.answer().attachment,
                plan,
            },
        )
        .ok()
        .unwrap();
    let applied = revised.plan.pictures[0].bitrate_kbps;
    assert_ne!(applied, initial);
    assert_eq!(run.link.output.max_bitrate_kbps(), Some(applied));
    run.signal(2);
    run.moving(false).await;
    assert_eq!(
        run.link.output.max_bitrate_kbps(),
        Some(applied),
        "PLAN bitrate reverted after roam"
    );
    run.stop().await;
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
        || run.link.peer().ip() == std::net::IpAddr::from([127, 0, 0, 2]),
    )
    .await;

    // Followed by 8 sequential completed flips on the same lossy line (20 flips total).
    let sequential = [3u8, 4, 1, 2, 3, 4, 1, 2];
    for octet in sequential {
        let target = std::net::IpAddr::from([127, 0, 0, octet]);
        play.roam_to(Some(target)).unwrap();
        until(
            "completed sequential lossy flip",
            Duration::from_secs(6),
            || run.link.peer().ip() == target,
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
