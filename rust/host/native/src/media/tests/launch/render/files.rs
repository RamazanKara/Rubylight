//! Exercise the real media worker, file worker and receiver together. A
//! standing queue closes only the bulk window. Sound has its own socket.
#[cfg(target_os = "linux")]
mod line;
mod roam;
use super::*;
use crate::{Listener as Host, media::Link};
use nightjar_engine::http::TransferCancel;
use nightjar_native::play::Started;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    time::{Duration, Instant},
};

struct Running {
    host: Host,
    started: Started,
    client: Arc<Client<()>>,
    link: Arc<Link>,
    out: Output,
    recorder: Arc<reconnect_harness::Fixture>,
    uploaded: Arc<AtomicUsize>,
}

async fn start(f: &Fixture, size: u64, out: Output) -> Running {
    start_on(f, size, out, |addr| addr.port()).await
}

async fn start_on(
    f: &Fixture,
    size: u64,
    out: Output,
    route: impl FnOnce(std::net::SocketAddr) -> u16,
) -> Running {
    let client = f.client(u32::MAX);
    let recorder = Arc::new(reconnect_harness::Fixture {
        delivery_clock: out.clock,
        ..Default::default()
    });
    f.host.set_reconnect_fixture(recorder.clone());
    let uploaded = Arc::new(AtomicUsize::new(0));
    let routes = butterpollo_stream::paired_https::router(
        f.host.clone(),
        crate::tests::bulk::copy::counted(size, uploaded.clone()),
    );
    let (app, host) = super::super::desktop_with(f, routes);
    let id = &f.host.identity;
    let device = ClientIdentity::from_pem(client.uuid, &id.certificate, &id.private_pem).unwrap();
    let port = route(host.endpoint.local_addr().unwrap());
    let pc = Arc::new(
        Client::<()>::new("127.0.0.1", port + 5, Arc::new(device))
            .unwrap()
            .with_https_port(port),
    );
    pc.pin_server_certificate_der(Some(id.der.clone()));
    let client = pc.clone();
    let play = tokio::task::spawn_blocking(move || Play::start(&pc, launch(app.id())))
        .await
        .unwrap()
        .unwrap();
    let shared = Arc::new(Shared::new(Arc::new(out.clone()), false, false));
    let started = play
        .start_media(
            SessionConfig::default(),
            Box::new(out.clone()),
            Box::new(out.clone()),
            shared.clone(),
            Arc::new(AudioShared::default()),
        )
        .unwrap();
    shared.started();
    until("decoded picture and sound", WAIT, || {
        out.video.load(Ordering::Relaxed) >= 3 && out.audio.load(Ordering::Relaxed) >= 3
    })
    .await;
    let link = host.service.hub.as_ref().unwrap().player(&id.der).unwrap();
    Running {
        uploaded,
        recorder,
        host,
        started,
        client,
        link,
        out,
    }
}
impl Running {
    async fn stop(self) {
        tokio::task::spawn_blocking(move || drop(self.started))
            .await
            .unwrap();
        self.host.shutdown().await;
    }
}

struct Count(Arc<AtomicUsize>);
impl Write for Count {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.fetch_add(data.len(), Ordering::Relaxed);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct WaitingSink<'a> {
    staged: &'a mut dyn Write,
    sum: Sha256,
    player: Arc<Link>,
    first: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Write for WaitingSink<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.staged.write_all(data)?;
        self.sum.update(data);
        if let Some(first) = self.first.take() {
            self.player.output.close_file_window(true);
            first.send(()).unwrap();
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.staged.flush()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real 5, 17 and 18 second file deadlines"]
async fn bulk_wait_cancel_resume_and_expire_beside_play() {
    const SIZE: u64 = 128 << 10;
    let fixture = Fixture::new();
    let run = start(&fixture, SIZE, Output::default()).await;
    for seconds in [5, 17, 0, 19] {
        let client = run.client.clone();
        let player = run.link.clone();
        let (first, started) = tokio::sync::oneshot::channel();
        let stop = Arc::new(TransferCancel::new());
        let cancel = stop.clone();
        let row = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let waiting = row.clone();
        let dir = fixture
            .host
            .config_path
            .parent()
            .unwrap()
            .join(seconds.to_string());
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("out");
        let work = tokio::task::spawn_blocking(move || {
            nightjar_engine::http::transfers::download_into(&target, |staged| {
                let mut sink = WaitingSink {
                    staged,
                    sum: Sha256::new(),
                    player,
                    first: Some(first),
                };
                let result = client.download_file(
                    "x",
                    SIZE,
                    &mut sink,
                    &mut |_, _| {
                        if cancel.waiting_since().is_some() {
                            waiting.store(true, Ordering::Relaxed);
                        }
                    },
                    &cancel,
                );
                if let Ok(n) = result {
                    assert_eq!(n, SIZE);
                    assert!(Sha256::digest([37; SIZE as usize]) == sink.sum.finalize());
                }
                result
            })
        });
        tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
        let since = Instant::now();
        let mut last = (0, 0);
        let mut n = 0;
        while since.elapsed() < Duration::from_secs(seconds.max(2)) {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let v = run.out.video.load(Ordering::Relaxed);
            let a = run.out.audio.load(Ordering::Relaxed);
            assert!(v > last.0 && a > last.1, "media stopped during file wait");
            last = (v, a);
            n += 1;
        }
        assert!(row.load(Ordering::Relaxed));
        if seconds < 18 {
            assert!(stop.waiting_since().is_some());
        }
        let resume = Instant::now();
        if seconds == 0 {
            stop.cancel();
        } else {
            run.link.output.close_file_window(false);
        }
        let result = tokio::time::timeout(WAIT, work).await.unwrap().unwrap();
        assert_eq!(result.is_ok(), matches!(seconds, 5 | 17), "{seconds}s");
        assert_eq!(
            std::fs::read_dir(dir).unwrap().count(),
            usize::from(result.is_ok())
        );
        if seconds > 18 {
            use nightjar_engine::http::{Error, FileError};
            assert!(
                matches!(result, Err(FileError::Host(Error::Io(e))) if e.kind() == std::io::ErrorKind::TimedOut)
            );
        }
        assert!(stop.waiting_since().is_none());
        if seconds == 0 {
            assert!(resume.elapsed() < Duration::from_millis(300));
            run.link.output.close_file_window(false);
        }
        eprintln!(
            "window={seconds}s samples={n} video={} sound={} after_wait={:?}",
            last.0,
            last.1,
            resume.elapsed()
        );
    }
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_play_clipboard_blob_roundtrip() {
    clipboard_on_path(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_punched_path_roundtrip_on_picture_socket() {
    clipboard_on_path(true).await;
}
async fn clipboard_on_path(punched: bool) {
    use rubylight_protocol::clipboard_sync::MIME_PNG;
    let fixture = Fixture::new();
    let run = start(&fixture, 1, Output::default()).await;
    run.started.playback.play.set_punched(punched);
    let client = run.client.clone();
    tokio::task::spawn_blocking(move || {
        let cancel = TransferCancel::new();
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01".to_vec();
        data.resize(100_000, 7);
        let reference = client
            .upload_clipboard_blob(MIME_PNG, &data, &cancel)
            .unwrap();
        let (kind, body) = client
            .download_clipboard_blob(&reference.id, &cancel)
            .unwrap();
        assert_eq!(kind, MIME_PNG);
        assert!(body == data);
    })
    .await
    .unwrap();
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "several seconds with only sound and bulk deliveries"]
async fn bulk_quiet_screen_still_delivers_and_yields_when_pictures_return() {
    let fixture = Fixture::new();
    let run = start(
        &fixture,
        1 << 31,
        Output {
            clock: Some(Instant::now()),
            ..Default::default()
        },
    )
    .await;
    let client = run.client.clone();
    run.started.playback.play.pause(true);
    until("park", WAIT, || run.link.current().unwrap().paused()).await;
    let cancel = Arc::new(TransferCancel::new());
    let bytes = Arc::new(AtomicUsize::new(0));
    let work = tokio::task::spawn_blocking({
        let stop = cancel.clone();
        let received = bytes.clone();
        move || {
            assert!(
                client
                    .download_file("x", 1 << 31, &mut Count(received), &mut |_, _| {}, &stop)
                    .is_err()
            );
        }
    });
    let count = || bytes.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let first = count();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let next = count();
    let picture = run.out.video.load(Ordering::Relaxed);
    run.out.times.lock().unwrap()[0].clear();
    run.started.playback.play.pause(false);
    until("first picture", WAIT, || {
        run.out.video.load(Ordering::Relaxed) > picture
    })
    .await;
    let returned = count();
    until("pictures return", WAIT, || {
        run.out.video.load(Ordering::Relaxed) >= picture + 10
    })
    .await;
    let resumed = count();
    let worst = run.out.times.lock().unwrap()[0][..10]
        .iter()
        .copied()
        .max()
        .unwrap();
    cancel.cancel();
    work.await.unwrap();
    eprintln!(
        "paused bytes in 3s={first}, in 6s={next}, first picture={returned}, tenth={resumed}, max_us={worst}"
    );
    assert!(first > 0 && next > first);
    // Allow one receive window already in transit when the first picture arrived.
    assert!(resumed - returned < 256 << 10);
    run.stop().await;
}

#[tokio::test]
async fn bulk_tightest_player_also_slows_a_different_device() {
    use super::super::{Peer, desktop_with, hello, socket};
    use rubylight_native::{
        Connection, Identity, client_config, endpoint,
        file::{Response, pace::Pressure},
        wire::route::RouteRequest,
    };
    let f = Fixture::new();
    let mut second = f.client(u32::MAX);
    let id = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    second.uuid = "another-device".into();
    second.cert = id.cert.pem();
    f.host.paired.write().unwrap().clients.push(second);
    let (_app, host) = desktop_with(
        &f,
        axum::Router::new().route(
            "/api/native/v1/files/content",
            axum::routing::get(|| async { vec![0u8; 65536] }),
        ),
    );
    let addr = host.endpoint.local_addr().unwrap();
    let a = Peer::new(&f, addr).await;
    let b = Peer::new(&f, addr).await;
    let hub = host.service.hub.as_ref().unwrap();
    let link = |peer: &Peer| {
        hub.routes.read().unwrap().peers[&peer._endpoint.local_addr().unwrap()]
            .upgrade()
            .unwrap()
    };
    let first = link(&a);
    let other = link(&b);
    for stream in [&first, &other] {
        stream
            .output
            .configure(5000, 256, Duration::from_millis(10));
    }
    for stream in [&first, &other] {
        stream.output.close_file_window(true);
        assert_eq!(hub.pressure(), Pressure::Hold);
        stream.output.close_file_window(false);
        assert_eq!(hub.pressure(), Pressure::Playing);
    }
    let ep = || {
        let mut ep = endpoint(socket(), None, Arc::new(())).unwrap();
        ep.set_default_client_config(
            client_config(
                Identity {
                    certificate: id.cert.der().clone(),
                    key: id.signing_key.serialize_der().try_into().unwrap(),
                },
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        ep
    };
    let foreign = Peer::on(ep(), addr, hello()).await;
    let separate = ep();
    let child =
        Connection::new(separate.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    let _guard = child
        .bind_bulk_sized(&foreign.conn, host.service.run, 256)
        .await
        .unwrap();
    // Exactly the main addresses are billed for primary traffic, so
    // file overhead and retransmissions cannot inflate the media rate.
    assert!(
        !hub.routes
            .read()
            .unwrap()
            .peers
            .contains_key(&separate.local_addr().unwrap())
    );
    other.output.close_file_window(true);
    let mut file = child
        .file(&RouteRequest {
            verb: "GET".into(),
            target: "/api/native/v1/files/content".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Answer(200, _)
    ));
    let mut buf = [0; 4096];
    assert!(
        tokio::time::timeout(Duration::from_millis(150), file.read(&mut buf))
            .await
            .is_err()
    );
    other.output.end_stream();
    let mut received = 0;
    while let Some(n) = file.read(&mut buf).await.unwrap() {
        received += n;
    }
    assert_eq!(received, 65536);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timing_report_records_a_live_native_track_without_stopping_either_socket() {
    use butterpollo_stream::timing_report::{Reply, call};
    use rubylight_native_api::timing_report::{Action, MAJOR, Phase, Request};
    let f = Fixture::new();
    let running = start(&f, 0, Output::default()).await;
    let host = &f.host;
    let session = host
        .sessions
        .lock()
        .unwrap()
        .active
        .values()
        .next()
        .unwrap()
        .clone();
    let attachment = session.timing_report.attachment.load(Ordering::Acquire);
    assert_ne!(attachment, 0);
    let request = |handle, action| {
        call(
            host,
            None,
            Request {
                version: MAJOR,
                stream: session.launch.id.clone(),
                attachment,
                handle,
                action,
            },
        )
        .unwrap()
    };
    let Reply::State(started) = request(0, Action::Start) else {
        panic!()
    };
    let video = || running.out.video.load(Ordering::Relaxed);
    let sound = || running.out.audio.load(Ordering::Relaxed);
    let before = video();
    until("timing samples", WAIT, || video() >= before + 5).await;
    let id = started.handle;
    request(id, Action::Stop);
    until(
        "PC-only ZIP",
        WAIT,
        || matches!(request(id, Action::Status), Reply::State(s) if s.phase == Phase::Ready),
    )
    .await;
    let Reply::State(done) = request(id, Action::Status) else {
        panic!()
    };
    assert!(done.first.is_some() && done.last > done.first);
    assert_eq!(done.origins.len(), 1);
    assert_ne!(done.origins[0].epoch, 0);
    let Reply::Bytes(bytes) = request(id, Action::Fetch { offset: 0 }) else {
        panic!()
    };
    assert!(bytes.starts_with(b"PK"));
    request(id, Action::Discard);
    let (a, v) = (sound(), video());
    until("audio and video after discard", WAIT, || {
        sound() > a && video() > v
    })
    .await;
    running.stop().await;
}
