//! A deliberate stop must outlive the caller without holding onto the app.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

async fn done(conn: &Connection) {
    let closed = timeout(Duration::from_secs(3), conn.closed())
        .await
        .expect("the peer did not receive DONE");
    assert!(
        matches!(closed, ConnectionError::ApplicationClosed(ref c)
        if c.error_code == close::DONE.into()),
        "{closed:?}"
    );
}

#[tokio::test]
async fn end_survives_first_packet_loss_and_a_200_ms_round_trip() {
    timeout(Duration::from_secs(6), async {
        let (server, _) = pair();
        let host = server.local_addr().unwrap();
        // Proxy just the control socket. Answer the picture challenge from
        // the same port, exactly as with the direct loopback fixture.
        let (socket, port) = loop {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let port = socket.local_addr().unwrap().port();
            if port <= u16::MAX - 5 {
                break (socket, port);
            }
        };
        socket.set_nonblocking(true).unwrap();
        let pc = HostClient::new("127.0.0.1", port + 5, Arc::new(fixture()))
            .unwrap()
            .with_https_port(port);
        pc.pin_server_certificate_der(Some(fixture_host().certificate_der().to_vec()));
        let relay = Arc::new(tokio::net::UdpSocket::from_std(socket.try_clone().unwrap()).unwrap());
        let (tx, mut incoming) = mpsc::channel(16);
        let stopping = Arc::new(AtomicBool::new(false));
        let armed = stopping.clone();
        let (lost, dropped) = oneshot::channel();
        let proxy = tokio::spawn(async move {
            let mut lost = Some(lost);
            let mut buf = vec![0; 65536];
            let mut client = None;
            loop {
                let (n, from) = relay.recv_from(&mut buf).await.unwrap();
                let peer = *client.get_or_insert(from);
                let to = if from == host {
                    peer
                } else if from == peer {
                    host
                } else {
                    tx.send((from, buf[..n].to_vec())).await.unwrap();
                    continue;
                };
                if !armed.load(Ordering::Acquire) {
                    relay.send_to(&buf[..n], to).await.unwrap();
                    continue;
                }
                // A short ACK is not the stream carrying the END request.
                if from == peer
                    && n > 64
                    && let Some(lost) = lost.take()
                {
                    let _ = lost.send(());
                    continue;
                }
                let packet = buf[..n].to_vec();
                let relay = relay.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    relay.send_to(&packet, to).await.unwrap();
                });
            }
        });
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        stopping.store(true, Ordering::Release);
        let stop = tokio::task::spawn_blocking(move || drop(play));
        dropped.await.unwrap();
        stop.await.unwrap();
        expect_end(&conn, 1).await;
        done(&conn).await;
        proxy.abort();
    })
    .await
    .expect("END did not reach the PC after loss");
}

#[tokio::test]
async fn a_silent_pc_cannot_hold_the_player_or_the_next_launch() {
    timeout(Duration::from_secs(6), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) =
            start_for_stop(&server, pc.detached(), &socket, &mut incoming).await;
        let (started, mut terminated) = start_for_termination(play);
        let stopped = tokio::task::spawn_blocking(move || {
            let at = Instant::now();
            drop(started);
            at.elapsed()
        });
        let (_unanswered, end) = request(&conn).await;
        assert_eq!(end.method, method::END);
        let elapsed = stopped.await.unwrap();
        assert!(elapsed < Duration::from_millis(100), "{elapsed:?}");
        // All session and app owners are gone, even while the old END is pending.
        assert_eq!(terminated.recv().await, None);
        while incoming.try_recv().is_ok() {}
        let (next, new_conn, _new_urgent) =
            start_for_stop(&server, pc, &socket, &mut incoming).await;
        assert_ne!(conn.remote_address(), new_conn.remote_address());
        let second = tokio::task::spawn_blocking(move || drop(next));
        expect_end(&new_conn, 1).await;
        second.await.unwrap();
        done(&new_conn).await;
        done(&conn).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_player_stop_never_reports_connection_termination() {
    timeout(Duration::from_secs(5), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (started, mut terminated) = start_for_termination(play);
        let stop = tokio::task::spawn_blocking(move || drop(started));
        expect_end(&conn, 1).await;
        stop.await.unwrap();
        assert_eq!(terminated.recv().await, None);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_late_decoder_is_released_only_after_submit_returns() {
    struct Held {
        entered: mpsc::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
        cleaned: mpsc::Sender<()>,
    }
    impl VideoDecoder for Held {
        fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            self.entered.try_send(()).unwrap();
            let _ = self.release.recv_timeout(Duration::from_secs(5));
            DecodeStatus::Ok
        }
        fn cleanup(&mut self) {
            self.cleaned.try_send(()).unwrap();
        }
    }
    timeout(Duration::from_secs(6), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
        let (conn, _urgent, seal, _, pictures) = paths(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        let (entered, mut submitted) = mpsc::channel(1);
        let (cleaned, mut cleanup) = mpsc::channel(1);
        let (resume, release) = std::sync::mpsc::channel();
        let (output, _rx) = mpsc::channel(1);
        let session = Arc::new(Shared::new(Arc::new(Output(output.clone())), false, false));
        let mut config = SessionConfig::default();
        config.stream.video_capabilities = CAPABILITY_DIRECT_SUBMIT;
        let mut started = play
            .start_media(
                config,
                Box::new(Held {
                    entered,
                    release,
                    cleaned,
                }),
                Box::new(Output(output)),
                session.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        session.started();
        send_samples(&socket, &seal, pictures, conn.remote_address());
        submitted.recv().await.unwrap();
        started.playback.signal_stop();
        assert!(started.playback.join_until(Instant::now()).is_none());
        assert!(session.video_abandoned.load(Ordering::Acquire));
        assert!(cleanup.try_recv().is_err());
        resume.send(()).unwrap();
        assert_eq!(cleanup.recv().await, Some(()));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stopping_during_an_early_resume_dial_ends_only_the_original_attachment() {
    timeout(Duration::from_secs(8), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (started, mut terminated) = start_for_termination(play);
        // Keep QUIC up but ignore media clocks and path probes. The client
        // should dial before the old transport times out. Withhold the
        // second hello, so no RESUME could yet have been sent.
        let dial = Connection::new(server.accept().await.unwrap().await.unwrap()).unwrap();
        let mut hello = dial.accept().await.unwrap();
        hello.read_record(&mut Vec::new()).await.unwrap();
        let dropped = tokio::task::spawn_blocking(move || drop(started));
        expect_end(&conn, 1).await;
        dropped.await.unwrap();
        assert_eq!(terminated.recv().await, None);
        done(&conn).await;
    })
    .await
    .unwrap()
}
