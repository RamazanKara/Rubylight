//! Host crate to Nightjar's public blocking calls. Large fixtures are generated
//! and checksummed in flight. No file names or bytes go into diagnostics.
use super::*;
use axum::{
    body::{Bytes, HttpBody},
    http::StatusCode,
    routing::{get, post},
};
use butterpollo_stream::stream::reconnect_harness::{WAIT, until};
use http_body::Frame;
use nightjar_engine::http::{Client, ClientIdentity, TransferCancel};
use nightjar_native::{Pages, Policy};
use rubylight_native::file::CHUNK;
use sha2::{Digest, Sha256};
use std::{
    future::poll_fn,
    io::{self, Write},
    pin::Pin,
    task::{Context, Poll},
    time::Instant,
};

pub(crate) fn pc(f: &Fixture, port: u16) -> Arc<Client<()>> {
    let id = &f.host.identity;
    let device =
        ClientIdentity::from_pem("parity-device", &id.certificate, &id.private_pem).unwrap();
    let pc = Client::new("127.0.0.1", port.checked_add(5).unwrap(), Arc::new(device))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(id.der.clone()));
    Arc::new(pc)
}

async fn open(f: &Fixture, port: u16) -> (Pages, Arc<Client<()>>) {
    let client = pc(f, port);
    let page = Pages::new();
    page.open(&client, Policy::Required);
    until("paired", WAIT, || page.connected() == Some(true)).await;
    (page, client)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_real_router_refuses_before_reading_then_stores_and_returns_exact_bytes() {
    let f = Fixture::new();
    f.client(u32::MAX);
    f.host.file_transfers.fake_space(1 << 40, 1 << 41);
    let dir = f.host.config_path.parent().unwrap().join("transfer");
    let (h, _) = setup(&f);
    let (_page, client) = open(&f, h.endpoint.local_addr().unwrap().port()).await;
    let pc = client;
    tokio::task::spawn_blocking(move || {
        struct Never;
        impl io::Read for Never {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("read before refusal")
            }
        }
        let result = pc.upload_file("a", &mut Never, 1, &mut |_, _| {}, &TransferCancel::new());
        assert!(matches!(
            result,
            Err(nightjar_engine::http::FileError::Refused { .. })
        ));
    })
    .await
    .unwrap();
    drop(_page);
    {
        let mut config = f.host.config.write().unwrap();
        config
            .values
            .insert("file_transfer".into(), "enabled".into());
        config
            .values
            .insert("file_transfer_dir".into(), dir.display().to_string());
    }
    let (_page, client) = open(&f, h.endpoint.local_addr().unwrap().port()).await;
    let second = client.clone();
    tokio::task::spawn_blocking(move || {
        for size in [0, 1, 1 << 20] {
            let data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
            let stop = TransferCancel::new();
            let mut uploaded = None;
            let reply = client
                .upload_file(
                    "a",
                    &mut &data[..],
                    size,
                    &mut |n, t| uploaded = Some((n, t)),
                    &stop,
                )
                .unwrap();
            assert_eq!(reply.size, size);
            assert_eq!(uploaded, Some((size, size)));
            let mut out = vec![];
            let mut reported = 0;
            let n = client
                .download_file(&reply.name, size, &mut out, &mut |n, _| reported = n, &stop)
                .unwrap();
            assert_eq!((n, reported), (size, size));
            assert!(Sha256::digest(&data) == Sha256::digest(&out));
        }
        // The second allowance proves the host consumed a full credit and
        // opened an actual part file. Cancellation must discard just that one.
        let stop = TransferCancel::new();
        let mut source = CancelAfterCredit(&stop, 0);
        let result = client.upload_file("a", &mut source, 1 << 20, &mut |_, _| {}, &stop);
        assert!(stop.is_cancelled() && result.is_err());
    })
    .await
    .unwrap();
    until("partial upload discarded", WAIT, || {
        std::fs::read_dir(&dir).unwrap().count() == 3
    })
    .await;
    let result = tokio::task::spawn_blocking(move || {
        second.upload_file(
            "a",
            &mut &[0; 1000][..],
            4000,
            &mut |_, _| {},
            &TransferCancel::new(),
        )
    })
    .await
    .unwrap();
    use nightjar_engine::http::{Error, FileError};
    assert!(
        matches!(result, Err(FileError::Host(Error::InvalidArgument(s)))
            if s == "the upload ended after 1000 of 4000 bytes")
    );
    until("short upload discarded", WAIT, || {
        std::fs::read_dir(&dir).unwrap().count() == 3
    })
    .await;
}

struct CancelAfterCredit<'a>(&'a TransferCancel, u64);
impl io::Read for CancelAfterCredit<'_> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if self.1 >= rubylight_native::file::CREDIT {
            self.0.cancel();
        }
        self.1 += data.len() as u64;
        data.fill(0);
        Ok(data.len())
    }
}

struct Generated {
    left: u64,
    fail: bool,
    chunk: Bytes,
}
impl Generated {
    fn new(left: u64, fail: bool) -> Self {
        Self {
            left,
            fail,
            chunk: Bytes::from(vec![37; CHUNK]),
        }
    }
}
impl HttpBody for Generated {
    type Data = Bytes;
    type Error = io::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let n = self.left.min(CHUNK as u64);
        self.left -= n;
        Poll::Ready(if n > 0 {
            Some(Ok(Frame::data(self.chunk.slice(..n as usize))))
        } else if self.fail {
            Some(Err(io::ErrorKind::UnexpectedEof.into()))
        } else {
            None
        })
    }
}

#[derive(Default)]
struct Checksum(Sha256);
impl Write for Checksum {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        self.0.update(chunk);
        Ok(chunk.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn generated(size: u64) -> Router<Shared> {
    counted(size, Arc::default())
}

pub(crate) fn counted(size: u64, received: Arc<std::sync::atomic::AtomicUsize>) -> Router<Shared> {
    Router::new()
        .route(
            "/api/native/v1/files",
            post(move |mut body: Body| {
                let received = received.clone();
                async move {
                    let mut sum = Checksum::default();
                    let mut bytes = 0;
                    while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
                        let data = frame.unwrap().into_data().unwrap();
                        sum.write_all(&data).unwrap();
                        bytes += data.len() as u64;
                        received.store(bytes as usize, std::sync::atomic::Ordering::Release);
                    }
                    assert_eq!(bytes, size);
                    (
                        StatusCode::CREATED,
                        axum::Json(json!({"name":hex::encode(sum.0.finalize()),"size":bytes})),
                    )
                }
            }),
        )
        .route(
            "/api/native/v1/files/content",
            get(move || async move {
                (
                    [(header::CONTENT_LENGTH, size.to_string())],
                    Body::new(Generated::new(size, false)),
                )
            }),
        )
}

async fn loopback(size: u64, loss: u32) {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, _) = setup_with(&f, generated(size));
    let address = h.endpoint.local_addr().unwrap();
    let relay = udp();
    let port = relay.local_addr().unwrap().port();
    relay.set_nonblocking(true).unwrap();
    let relay = tokio::net::UdpSocket::from_std(relay).unwrap();
    let forward = tokio::spawn(async move {
        let mut buf = vec![0; 65536];
        let mut client = None;
        let mut count = 0u32;
        loop {
            let (n, from) = relay.recv_from(&mut buf).await.unwrap();
            let dest = if from == address {
                client.unwrap()
            } else {
                client = Some(from);
                address
            };
            if n > 1000 {
                count = count.wrapping_add(1);
                if (count * 37) % 100 < loss {
                    continue;
                }
            }
            relay.send_to(&buf[..n], dest).await.unwrap();
        }
    });
    let (_page, client) = open(&f, if loss == 0 { address.port() } else { port }).await;
    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let other = client.clone();
        let download = thread::spawn(move || {
            let mut sink = Checksum::default();
            let n = other
                .download_file("x", size, &mut sink, &mut |_, _| {}, &TransferCancel::new())
                .unwrap();
            assert_eq!(n, size);
            hex::encode(sink.0.finalize())
        });
        let result = client
            .upload_file(
                "x",
                &mut io::repeat(37),
                size,
                &mut |_, _| {},
                &TransferCancel::new(),
            )
            .unwrap();
        assert!(download.join().unwrap() == result.name);
        eprintln!(
            "simultaneous bytes each way={size} loss={loss}% elapsed={:?}",
            start.elapsed()
        );
    })
    .await
    .unwrap();
    forward.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_both_directions_under_loss() {
    for loss in [0, 1, 3] {
        loopback(1 << 20, loss).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "generates and hashes four GiB on loopback"]
async fn bulk_generated_two_gib_each_way() {
    loopback(1u64 << 31, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_unknown_length_requires_clean_fin_and_drops_partial_on_error() {
    for (length, fail, ok) in [
        (None, false, true),
        (None, true, false),
        (Some(1u64), false, false),
        (Some(2 * CHUNK as u64), false, false),
    ] {
        let f = Fixture::new();
        f.client(u32::MAX);
        let (h, _) = setup_with(
            &f,
            Router::new().route(
                "/api/native/v1/folders/{key}/content",
                get(move || async move {
                    let mut response = axum::response::Response::new(Body::new(Generated::new(
                        CHUNK as u64,
                        fail,
                    )));
                    if let Some(n) = length {
                        response
                            .headers_mut()
                            .insert(header::CONTENT_LENGTH, n.into());
                    }
                    response
                }),
            ),
        );
        let (_page, client) = open(&f, h.endpoint.local_addr().unwrap().port()).await;
        let dir = f.host.config_path.parent().unwrap().join("out");
        std::fs::create_dir(&dir).unwrap();
        tokio::task::spawn_blocking(move || {
            let path = dir.join("result");
            let result = nightjar_engine::http::transfers::download_into(&path, |sink| {
                client.download_folder_file_stream(
                    "x",
                    "x",
                    None,
                    sink,
                    &mut |_, _| {},
                    &TransferCancel::new(),
                )
            });
            assert_eq!(result.is_ok(), ok);
            assert_eq!(std::fs::read_dir(dir).unwrap().count(), usize::from(ok));
            if ok {
                assert_eq!(result.unwrap(), CHUNK as u64);
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_clipboard_ranges_chunk_refusals_and_app_art() {
    use butterpollo_session::session::Role;
    use butterpollo_stream::stream::clipboard_blobs::{CLIPBOARD_BLOBS as store, CopyProgress};

    let f = Fixture::new();
    let mut device = f.client(u32::MAX);
    device.uuid = "bulk-parts".into();
    let id = device.uuid.clone();
    f.host.paired.write().unwrap().clients[0].uuid = id.clone();
    let _stream = f.session(device, Role::Stream);
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("file_transfer".into(), "true".into());
    let path = f.host.config_path.parent().unwrap().join("offer");
    let size = (4 << 20) + 1;
    // The first range spans four MiB. Check the last byte in a second request.
    std::fs::File::create(&path).unwrap().set_len(size).unwrap();
    let offer = store.register_host_offer(&id, &[path]).unwrap();
    let routes = Router::new().route(
        "/appasset",
        get(|| async { Body::new(Generated::new(100_000, false)) }),
    );
    let (h, _) = setup_with(&f, routes);
    let (_page, client) = open(&f, h.endpoint.local_addr().unwrap().port()).await;
    tokio::task::spawn_blocking(move || {
        let stop = TransferCancel::new();
        let mut sink = Checksum::default();
        let n = client
            .download_clipboard_file_to_writer(&offer.id, 0, size, &mut sink, &stop)
            .unwrap();
        assert_eq!(n, size);
        let mut sum = Sha256::new();
        for _ in 0..64 {
            sum.update([0; CHUNK]);
        }
        sum.update([0]);
        assert!(sink.0.finalize() == sum.finalize());
        let ticket = || store.register_chunk_ticket(&id, 64, CopyProgress::new(64));
        let (part, rx) = ticket();
        client
            .upload_file_transfer_chunk(&part, &[7; 64], &stop)
            .unwrap();
        assert!(rx.try_recv().unwrap().unwrap() == [7; 64]);
        let (part, rx) = ticket();
        client
            .reject_file_transfer_chunk(&part, "unavailable")
            .unwrap();
        assert!(rx.try_recv().unwrap().is_err());
        assert_eq!(client.box_art(1).unwrap().len(), 100_000);
        store.release_device(&id);
    })
    .await
    .unwrap();
}

async fn scripted_child(endpoint: &Endpoint, bulk: bool) -> (Connection, Stream) {
    use rubylight_native::wire::hello::BulkHello;
    let conn = Connection::new(endpoint.accept().await.unwrap().await.unwrap()).unwrap();
    let mut urgent = conn.accept().await.unwrap();
    let mut buf = Vec::new();
    let hello = urgent.read_record(&mut buf).await.unwrap();
    if bulk {
        let proof = BulkHello::decode(hello).unwrap();
        assert!(proof.receive_kib > 0);
    } else {
        assert!(ClientHello::decode(hello).is_some());
    }
    buf.clear();
    assert!(
        HostHello {
            version: VERSION,
            run: [1; 16],
            ..Default::default()
        }
        .encode_into(&mut buf)
    );
    urgent.write_record(&buf).await.unwrap();
    conn.paired();
    (conn, urgent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_client_rejects_short_clean_fin_and_missing_listed_length() {
    use rubylight_native::wire::route::FileAnswer;
    let f = Fixture::new();
    let config = server_config(identity(&f.host).unwrap(), tls::native_proof()).unwrap();
    let server = endpoint(udp(), Some(config), Arc::new(())).unwrap();
    let (page, (parent, _guard)) = tokio::join!(
        open(&f, server.local_addr().unwrap().port()),
        scripted_child(&server, false)
    );
    let (_page, client) = page;
    let work = tokio::task::spawn_blocking(move || {
        for expected in [Some(1), None, Some(2)] {
            let mut sink = Vec::new();
            let result =
                client.download_file("x", 2, &mut sink, &mut |_, _| {}, &TransferCancel::new());
            assert_eq!(sink.len(), expected.unwrap_or(0));
            assert_eq!(result.is_ok(), expected == Some(2));
        }
    });
    let (child, _channel) = scripted_child(&server, true).await;
    assert_ne!(child.remote_address(), parent.remote_address());
    for (bytes, n) in [(Some(2), 1), (None, 2), (Some(2), 2)] {
        let mut file = File::new(child.accept().await.unwrap()).unwrap();
        let _ = file.request().await.unwrap();
        file.answer(
            200,
            &FileAnswer {
                bytes,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        file.write(&[0; 2][..n]).await.unwrap();
        file.finish().unwrap();
    }
    timeout(WAIT, work).await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_fifth_call_waits_and_drains_after_hide() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let f = Fixture::new();
    f.client(u32::MAX);
    let count = Arc::new(AtomicUsize::default());
    let hold = Arc::new(tokio::sync::Semaphore::new(0));
    let handler = {
        let gate = hold.clone();
        let calls = count.clone();
        get(move || async move {
            calls.fetch_add(1, Ordering::Relaxed);
            gate.acquire().await.unwrap().forget();
            [0u8; 1].to_vec()
        })
    };
    let (host, _) = setup_with(
        &f,
        Router::new().route("/api/native/v1/files/content", handler),
    );
    let (pages, client) = open(&f, host.endpoint.local_addr().unwrap().port()).await;
    let mut calls = vec![];
    let cancel = Arc::new(TransferCancel::new());
    for i in 0..5 {
        let pc = client.clone();
        let transfer = if i == 4 {
            cancel.clone()
        } else {
            Arc::new(TransferCancel::new())
        };
        calls.push(tokio::task::spawn_blocking(move || {
            pc.download_file("x", 1, &mut io::sink(), &mut |_, _| {}, &transfer)
        }));
        if i == 3 {
            until("four active", WAIT, || count.load(Ordering::Relaxed) == 4).await;
        }
    }
    until("fifth waiting", WAIT, || cancel.waiting_since().is_some()).await;
    assert_eq!(count.load(Ordering::Relaxed), 4);
    pages.hide();
    hold.add_permits(5);
    for call in calls {
        assert_eq!(timeout(WAIT, call).await.unwrap().unwrap().unwrap(), 1);
    }
    assert_eq!(count.load(Ordering::Relaxed), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_cached_child_reconnects_after_child_close() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (host, _) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files/content",
            get(|| async { [7u8; 4].to_vec() }),
        ),
    );
    let (_pages, client) = open(&f, host.endpoint.local_addr().unwrap().port()).await;
    let run = || {
        let pc = client.clone();
        tokio::task::spawn_blocking(move || {
            pc.download_file(
                "x",
                4,
                &mut io::sink(),
                &mut |_, _| {},
                &TransferCancel::new(),
            )
        })
    };
    assert_eq!(timeout(WAIT, run()).await.unwrap().unwrap().unwrap(), 4);
    // Close only the cached bulk child while keeping the parent open; once the
    // close reaches the client, the pool must dial a replacement child and
    // complete the next transfer.
    host.service.parents.close_children();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(timeout(WAIT, run()).await.unwrap().unwrap().unwrap(), 4);
}
