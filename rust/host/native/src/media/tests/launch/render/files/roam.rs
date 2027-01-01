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
        let fixture = Fixture::new();
        let mut line = Line::default();
        let run = start_on(&fixture, 1, Output::default(), |addr| line.listen(addr)).await;
        let play = &run.started.playback.play;
        let old = play.answer().attachment;
        let media = run.host.service.pipeline.clone().unwrap();
        let mut poll = media.recorded_input(&fixture.host);
        let (driver, send) = run.keyboard();
        send.send(true).unwrap();
        driver.waker().unpark();
        until("down before cut", WAIT, || {
            poll();
            run.edges() == [true]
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
        eprintln!(
            "outage {seconds}s input={edges:?}, host release calls={}",
            releases() - before
        );
        assert_eq!(
            edges,
            [true, true, false],
            "reassert held state, then release on key up"
        );
        run.gaps("outage");
        drop(driver);
        run.stop().await;
    }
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

/// A bidirectional 20 Mbit/s path with a 60 ms round trip and MTU 1280.
/// Exercise both a cold start and an in-progress transfer with queued data.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "isolated shaped loopback with two addresses, run alone"]
async fn native_stream_roam_with_upload() {
    assert_eq!(std::env::var("RUBYLIGHT_LINE_MBPS").as_deref(), Ok("20"));
    let mut passed = true;
    for (mode, moving) in [
        ("idle", true),
        ("upload", true),
        ("download", true),
        ("upload", false),
        ("download", false),
    ] {
        let fixture = Fixture::new();
        let size = if moving { 500_000_000 } else { 12_000_000 };
        let run = start(&fixture, size, Output::default()).await;
        let old = run.started.playback.play.answer().attachment;
        let media = run.host.service.pipeline.clone().unwrap();
        let mut poll = media.recorded_input(&fixture.host);
        let (driver, send) = run.keyboard();
        if !moving {
            run.signal(2);
            run.moving(false).await;
        }
        let bytes = Arc::new(AtomicUsize::new(0));
        let worker = match mode {
            "upload" => Some(run.upload(size)),
            "download" => {
                let mut sink = Count(bytes.clone());
                let pc = run.client.clone();
                Some(tokio::task::spawn_blocking(move || {
                    assert_eq!(
                        pc.download_file(
                            "x",
                            size,
                            &mut sink,
                            &mut |_, _| {},
                            &TransferCancel::new()
                        )
                        .unwrap(),
                        size
                    );
                }))
            }
            _ => None,
        };
        let read = || run.uploaded.load(Ordering::Acquire) + bytes.load(Ordering::Relaxed);
        if moving && let Some(worker) = &worker {
            until("fast transfer", Duration::from_secs(120), || {
                poll();
                assert!(!worker.is_finished(), "early finish at {} bytes", read());
                read() >= 470_000_000
            })
            .await;
        }
        run.retain_last_callback();
        let start = Instant::now();
        let mut n = read();
        eprintln!("mode={mode} moving={moving} start after {n} bytes");
        if moving {
            run.signal(2);
        }
        let mut recovered = false;
        for i in 0..8 {
            send.send(i % 2 == 0).unwrap();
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
            let now = read();
            let rate = (now - n) as f64 * 16e-6;
            n = now;
            eprintln!(
                "{mode} moving={moving} t={} ms file={rate:.3} Mbit/s input_ms={applied:?}",
                (i + 1) * 500
            );
            // The first sample after migration includes the old flight.
            if (1..6).contains(&i) && rate >= 14.0 {
                recovered = true;
            }
        }
        run.gaps(mode);
        poll();
        assert_eq!(run.started.playback.play.answer().attachment, old);
        assert!(run.link.live());
        assert_eq!(
            run.edges(),
            [true, false, true, false, true, false, true, false]
        );
        if let Some(worker) = worker {
            if !recovered {
                passed = false;
            }
            if !worker.is_finished() {
                run.signal(1);
            }
            until("complete response", Duration::from_secs(90), || {
                poll();
                worker.is_finished()
            })
            .await;
            worker.await.unwrap();
            assert_eq!(read(), size as usize);
        }
        drop(driver);
        run.stop().await;
    }
    assert!(passed, "did not reach 70% in three seconds");
}
