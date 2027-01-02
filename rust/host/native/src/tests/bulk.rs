//! Native FILE admission and stream isolation on ephemeral loopback sockets.
use super::*;
use rubylight_native::{
    file::{File, Response},
    wire::route::RouteRequest,
};

fn get() -> RouteRequest {
    RouteRequest {
        verb: "GET".into(),
        target: "/api/native/v1/files/content".into(),
        ..Default::default()
    }
}

async fn child(parent: &Connection, client: &Endpoint, run: [u8; 16]) -> (Connection, Stream) {
    let conn = Connection::new(
        client
            .connect(parent.remote_address(), "localhost")
            .unwrap()
            .await
            .unwrap(),
    )
    .unwrap();
    let urgent = conn.bind_bulk(parent, run).await.unwrap();
    (conn, urgent)
}

#[tokio::test]
async fn bulk_requires_same_paired_parent_and_closes_with_it() {
    let f = Fixture::new();
    let (h, client) = setup(&f);
    let addr = h.endpoint.local_addr().unwrap();
    let (unknown, _guard, _) = connect(addr, &client).await;
    let denied =
        Connection::new(client.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    assert!(denied.bind_bulk(&unknown, [1; 16]).await.is_err());
    f.client(u32::MAX);
    let (parent, _guard, hello) = connect(addr, &client).await;
    let orphan =
        Connection::new(client.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    assert!(orphan.bind_bulk(&unknown, hello.run).await.is_err());
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let duplicate =
        Connection::new(client.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    assert!(duplicate.bind_bulk(&parent, hello.run).await.is_err());
    assert!(
        bulk.request(
            &Request {
                method: method::IDENTIFY,
                ..Default::default()
            },
            0
        )
        .await
        .is_err()
    );
    assert!(parent.file(&get()).await.unwrap().response().await.is_err());
    let mut download = bulk.file(&get()).await.unwrap();
    assert!(matches!(
        download.response().await.unwrap(),
        Response::Answer(400..=499, _)
    ));
    assert_eq!(call(&parent, method::IDENTIFY, json!({})).await.status, 200);
    parent.close(close::DONE);
    timeout(Duration::from_secs(2), bulk.closed())
        .await
        .unwrap();
}

#[tokio::test]
async fn bulk_stream_cap_per_device_cancellation_and_revoke() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(|body: Body| async move {
                axum::body::to_bytes(body, 1 << 20).await.unwrap()
            }),
        ),
    );
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let request = RouteRequest {
        verb: "POST".into(),
        target: "/api/native/v1/files".into(),
        bytes: 256,
        ..Default::default()
    };
    let mut holding = Vec::<File>::new();
    for _ in 0..crate::admission::FILES {
        let mut upload = bulk.file(&request).await.unwrap();
        assert!(matches!(
            upload.response().await.unwrap(),
            Response::Credit(_)
        ));
        holding.push(upload);
    }
    assert!(bulk.file(&request).await.unwrap().response().await.is_err());
    drop(holding.pop());
    let upload = holding.last_mut().unwrap();
    upload.write(&[0; 256]).await.unwrap();
    upload.finish().unwrap();
    assert!(matches!(
        upload.response().await.unwrap(),
        Response::Answer(200, _)
    ));
    assert_eq!(call(&parent, method::IDENTIFY, json!({})).await.status, 200);
    f.host.paired.write().unwrap().clients[0].enabled = false;
    timeout(Duration::from_secs(2), bulk.closed())
        .await
        .unwrap();
    assert!(holding[0].response().await.is_err());
}

pub(crate) mod copy;

#[tokio::test]
async fn bulk_upload_credit_waits_for_the_body_consumer() {
    use axum::body::HttpBody;
    use rubylight_native::file::{CHUNK, CREDIT};
    use std::{future::poll_fn, pin::Pin};
    let f = Fixture::new();
    f.client(u32::MAX);
    let next = Arc::new(tokio::sync::Notify::new());
    let disk = next.clone();
    let (h, client) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(move |mut body: Body| async move {
                let first = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
                    .await
                    .unwrap()
                    .unwrap();
                let first = first.into_data().unwrap().len();
                assert!((1..=CHUNK).contains(&first));
                disk.notified().await;
                assert_eq!(
                    axum::body::to_bytes(body, CREDIT as usize)
                        .await
                        .unwrap()
                        .len(),
                    CREDIT as usize + 1 - first
                );
            }),
        ),
    );
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let mut upload = bulk
        .file(&RouteRequest {
            verb: "POST".into(),
            target: "/api/native/v1/files".into(),
            bytes: CREDIT + 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let Response::Credit(credit) = upload.response().await.unwrap() else {
        panic!()
    };
    assert_eq!((credit.offset, credit.bytes), (0, CREDIT));
    // A STREAM header consumes some initial QUIC window too. Don't
    // require a sender to finish that whole write while the disk waits.
    upload.write(&vec![0; CHUNK]).await.unwrap();
    // A credit may never run ahead of both the consumer and the allowance.
    assert!(
        timeout(Duration::from_millis(100), upload.response())
            .await
            .is_err()
    );
    next.notify_one();
    // A sliding window refills while most of the initial grant is
    // still unused. Waiting until CREDIT drains would cost a round trip.
    let Ok(Ok(Response::Credit(credit))) = timeout(Duration::from_secs(2), upload.response()).await
    else {
        panic!("no refill while the first grant is in flight")
    };
    assert_eq!((credit.offset, credit.bytes), (CREDIT, 1));
    upload
        .write(&vec![0; CREDIT as usize - CHUNK])
        .await
        .unwrap();
    upload.write(&[0]).await.unwrap();
    upload.finish().unwrap();
    assert!(matches!(
        upload.response().await.unwrap(),
        Response::Answer(200, _)
    ));
}

#[tokio::test]
#[ignore = "the real QUIC keepalive and 60 second child idle limit"]
async fn bulk_idle_expires_only_the_child_and_allows_reopening() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup(&f);
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let started = std::time::Instant::now();
    let idle = rubylight_native::file::IDLE;
    timeout(idle + Duration::from_secs(3), bulk.closed())
        .await
        .unwrap();
    assert!(started.elapsed() + Duration::from_millis(100) >= idle);
    assert_eq!(call(&parent, method::IDENTIFY, json!({})).await.status, 200);
    let (again, _channel) = child(&parent, &client, hello.run).await;
    assert!(matches!(
        again.file(&get()).await.unwrap().response().await.unwrap(),
        Response::Answer(400..=499, _)
    ));
}

fn upload(bytes: u64) -> RouteRequest {
    RouteRequest {
        verb: "POST".into(),
        target: "/api/native/v1/files".into(),
        bytes,
        ..Default::default()
    }
}

#[tokio::test]
async fn bulk_route_observes_partial_reads_and_its_own_deadline() {
    use axum::{body::HttpBody, http::StatusCode};
    use std::{future::poll_fn, pin::Pin};
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(|mut body: Body| async move {
                let frame = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(frame.into_data().unwrap().len(), 1);
                // The route must still be polled while the next read is outstanding.
                let more = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx));
                assert!(timeout(Duration::from_millis(50), more).await.is_err());
                StatusCode::FORBIDDEN
            }),
        ),
    );
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let mut file = bulk.file(&upload(128)).await.unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Credit(_)
    ));
    file.write(&[0]).await.unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(2), file.response()).await,
        Ok(Ok(Response::Answer(403, _)))
    ));
}

#[tokio::test]
async fn bulk_short_success_becomes_refusal() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup_with(
        &f,
        Router::new().route("/api/native/v1/files", axum::routing::post(|| async {})),
    );
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let mut file = bulk.file(&upload(64)).await.unwrap();
    assert!(matches!(
        file.response().await,
        Ok(Response::Answer(400, _))
    ));
}

#[tokio::test]
async fn bulk_ignores_fps_change_but_revokes_on_access_change() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(|body: Body| async move {
                axum::body::to_bytes(body, 1024).await.unwrap()
            }),
        ),
    );
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let mut file = bulk.file(&upload(64)).await.unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Credit(_)
    ));
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("fps".into(), "120".into());
    tokio::time::sleep(Duration::from_millis(400)).await;
    file.write(&[0; 64]).await.unwrap();
    file.finish().unwrap();
    assert!(matches!(
        file.response().await,
        Ok(Response::Answer(200, _))
    ));
    for config in [true, false] {
        let mut file = bulk.file(&upload(64)).await.unwrap();
        assert!(matches!(
            file.response().await.unwrap(),
            Response::Credit(_)
        ));
        if config {
            f.host
                .config
                .write()
                .unwrap()
                .values
                .insert("file_transfer".into(), "disabled".into());
        } else {
            f.host.paired.write().unwrap().clients[0].perm = 1;
        }
        let Ok(Err(err)) = timeout(Duration::from_secs(2), file.response()).await else {
            panic!("expected a revocation")
        };
        assert!(
            matches!(err.get_ref().and_then(|e|e.downcast_ref::<rubylight_native::quinn::ReadError>()),Some(rubylight_native::quinn::ReadError::Reset(code)) if code.into_inner()==u64::from(close::REVOKED))
        );
        assert_eq!(call(&parent, method::IDENTIFY, json!({})).await.status, 200);
    }
}

#[tokio::test]
async fn bulk_parent_binding_checks_identity_address_and_route() {
    use rubylight_native::quinn::ReadError;
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup(&f);
    let addr = h.endpoint.local_addr().unwrap();
    let (parent, _guard, hello) = connect(addr, &client).await;
    let second = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let mut device = f.host.paired.read().unwrap().clients[0].clone();
    device.uuid = "second-device".into();
    device.cert = second.cert.pem();
    f.host.paired.write().unwrap().clients.push(device);
    let dial = |socket, id| {
        let mut ep = endpoint(socket, None, Arc::new(())).unwrap();
        ep.set_default_client_config(client_config(id, Some(&f.host.identity.der), false).unwrap());
        ep
    };
    let other = dial(
        udp(),
        Identity {
            certificate: second.cert.der().clone(),
            key: second.signing_key.serialize_der().try_into().unwrap(),
        },
    );
    // A paired peer, even on the same host, cannot use another certificate's exporter.
    let (_paired, _channel, reply) = connect(addr, &other).await;
    assert_ne!(reply.permissions, 0);
    let conn = Connection::new(other.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    assert!(conn.bind_bulk(&parent, hello.run).await.is_err());
    #[cfg(target_os = "linux")]
    {
        let wrong = dial(
            UdpSocket::bind("127.0.0.2:0").unwrap(),
            identity(&f.host).unwrap(),
        );
        let conn =
            Connection::new(wrong.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
        assert!(conn.bind_bulk(&parent, hello.run).await.is_err());
    }
    let separate = dial(udp(), identity(&f.host).unwrap());
    assert_ne!(separate.local_addr().unwrap(), client.local_addr().unwrap());
    let (conn, _bulk) = child(&parent, &separate, hello.run).await;
    for target in ["/launch", "/api/native/v1/session/end"] {
        let mut file = conn
            .file(&RouteRequest {
                target: target.into(),
                ..get()
            })
            .await
            .unwrap();
        let err = file.response().await.err().expect("route must be refused");
        assert!(
            matches!(err.get_ref().and_then(|e|e.downcast_ref::<ReadError>()),Some(ReadError::Reset(code)) if code.into_inner()==u64::from(close::NOT_ALLOWED))
        );
    }
    assert_eq!(call(&parent, method::IDENTIFY, json!({})).await.status, 200);
}

#[tokio::test]
async fn bulk_file_routes_match_paired_https_for_each_role() {
    use rubylight_native::wire::route::HEADERS;
    let targets = [
        ("GET", "/appasset"),
        ("GET", "/api/native/v1/files"),
        ("GET", "/api/native/v1/files/content"),
        ("POST", "/api/native/v1/files"),
        ("GET", "/api/native/v1/folders/invalid/entries"),
        ("GET", "/api/native/v1/folders/invalid/content"),
        ("PUT", "/api/native/v1/folders/invalid/content"),
        ("GET", "/api/native/v1/dvr/clips/invalid/content"),
        ("GET", "/api/native/v1/hub/covers/invalid"),
        ("GET", "/api/v1/clipboard/blob/invalid"),
        ("POST", "/api/v1/clipboard/blob"),
        ("POST", "/api/v1/file-transfer/chunk/invalid"),
        ("GET", "/api/v1/file-transfer/invalid/0"),
        ("GET", "/actions/clipboard?type=invalid"),
        ("POST", "/actions/clipboard?type=invalid"),
    ];
    for role in ["owner", "guest", "restricted"] {
        let f = super::parity::role_fixture(role);
        let (h, client) = setup(&f);
        let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        let (child, _urgent) = child(&parent, &client, hello.run).await;
        let https = paired_https::router(f.host.clone(), native_api::router());
        let long = format!(
            "/api/native/v1/folders/invalid/content?path={}",
            "%E8%89%B2".repeat(230)
        );
        let long_entries = format!(
            "/api/native/v1/folders/invalid/entries?path={}",
            "%E8%89%B2".repeat(230)
        );
        for (index, (verb, target)) in targets
            .into_iter()
            .chain([("GET", long.as_str()), ("GET", long_entries.as_str())])
            .enumerate()
        {
            let route = RouteRequest {
                verb: verb.into(),
                target: target.into(),
                ..Default::default()
            };
            assert!(rubylight_native::file::supported(verb, target));
            assert!(rubylight_native::routes::lookup(verb, target).is_none());
            let request = Http::builder()
                .method(verb)
                .uri(target)
                .extension(f.connection(true))
                .extension(tls::ConnectionEnd::default())
                .header(header::CONTENT_LENGTH, 0)
                .body(Body::empty())
                .unwrap();
            let (parts, expected) = https.clone().oneshot(request).await.unwrap().into_parts();
            let expected = axum::body::to_bytes(expected, 1 << 20).await.unwrap();
            let mut file = child.file(&route).await.unwrap();
            let Response::Answer(status, meta) = file.response().await.unwrap() else {
                panic!("unexpected credit")
            };
            assert_eq!(status, parts.status.as_u16(), "{role} case {index}");
            let field = |key: &str| parts.headers.get(key).map(|v| v.to_str().unwrap());
            assert!(
                meta.kind.as_deref() == field("content-type"),
                "{role} case {index}"
            );
            for name in HEADERS {
                assert!(
                    meta.headers
                        .iter()
                        .find(|(k, _)| *k == name)
                        .map(|(_, v)| v.as_str())
                        == field(name),
                    "{role} case {index}"
                );
            }
            let mut at = 0;
            let mut buf = [0; 4096];
            while let Some(n) = file.read(&mut buf).await.unwrap() {
                assert!(
                    expected.get(at..at + n) == Some(&buf[..n]),
                    "{role} case {index}"
                );
                at += n;
            }
            assert_eq!(at, expected.len(), "{role} case {index}");
        }
    }
}

#[tokio::test]
async fn timing_report_uses_route_for_control_and_bulk_for_typed_transfer() {
    use rubylight_native_api::timing_report::{CONTROL, Status, TRANSFER};
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client, butterpollo_session::session::Role::Stream);
    let (h, client) = setup(&f);
    let (parent, _guard, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let body = |action: Value, handle: u64| {
        serde_json::to_vec(&json!({"version":1,"stream":s.launch.id,"attachment":0,"handle":handle,"action":action})).unwrap()
    };
    let start = super::parity::request("POST", CONTROL, body(json!("start"), 0), 1);
    let started = parent.request(&start, 32768).await.unwrap();
    assert_eq!(started.status, 200);
    let state: Status = serde_json::from_slice(&started.body).unwrap();
    let stop = super::parity::request("POST", CONTROL, body(json!("stop"), state.handle), 2);
    assert_eq!(parent.request(&stop, 32768).await.unwrap().status, 200);
    let query = super::parity::request("POST", CONTROL, body(json!("status"), state.handle), 3);
    timeout(Duration::from_secs(3), async {
        loop {
            let r = parent.request(&query, 32768).await.unwrap();
            if serde_json::from_slice::<Status>(&r.body).unwrap().phase
                == rubylight_native_api::timing_report::Phase::Waiting
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(rubylight_native::routes::lookup("POST", TRANSFER).is_none());
    let (bulk, _urgent) = child(&parent, &client, hello.run).await;
    let payload = body(json!({"append":{"index":0,"finished":0}}), state.handle);
    let mut file = bulk
        .file(&RouteRequest {
            verb: "POST".into(),
            target: TRANSFER.into(),
            bytes: payload.len() as u64,
            kind: Some("application/json".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Credit(_)
    ));
    file.write(&payload).await.unwrap();
    file.finish().unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Answer(200, _)
    ));
    assert!(!s.stopping());
}

#[tokio::test]
async fn bulk_non_play_address_change_closes_with_again_and_revocation_with_revoked() {
    use rubylight_native::quinn::{ConnectionError, ReadError};
    use std::sync::atomic::{AtomicBool, Ordering};
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup_with(
        &f,
        Router::new().route(
            "/api/native/v1/files",
            axum::routing::post(|body: Body| async move {
                let _ = axum::body::to_bytes(body, 1 << 20).await;
            }),
        ),
    );
    let host_addr = h.endpoint.local_addr().unwrap();
    let (parent, _guard, hello) = connect(host_addr, &client).await;

    // Two distinct loopback ports on 127.0.0.1 simulate a non-Play NAT port rebind.
    let front = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_addr = front.local_addr().unwrap();
    let a = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let b = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    a.connect(host_addr).await.unwrap();
    b.connect(host_addr).await.unwrap();
    let switched = Arc::new(AtomicBool::new(false));
    let client_addr: Arc<std::sync::Mutex<Option<std::net::SocketAddr>>> = Default::default();
    let mut relay_tasks = Vec::new();
    for sock in [a.clone(), b.clone()] {
        let rx = sock;
        let tx = front.clone();
        let peer = client_addr.clone();
        relay_tasks.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok(n) = rx.recv(&mut buf).await {
                let target = *peer.lock().unwrap();
                if let Some(target) = target {
                    let _ = tx.send_to(&buf[..n], target).await;
                }
            }
        }));
    }
    let forward = {
        let front = front.clone();
        let switched = switched.clone();
        let peer = client_addr.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = front.recv_from(&mut buf).await {
                *peer.lock().unwrap() = Some(from);
                let out = if switched.load(Ordering::Acquire) {
                    &b
                } else {
                    &a
                };
                let _ = out.send(&buf[..n]).await;
            }
        })
    };

    let bulk = Connection::new(
        client
            .connect(relay_addr, "localhost")
            .unwrap()
            .await
            .unwrap(),
    )
    .unwrap();
    let _urgent = bulk.bind_bulk(&parent, hello.run).await.unwrap();
    let mut file = bulk.file(&upload(4096)).await.unwrap();
    assert!(matches!(
        file.response().await.unwrap(),
        Response::Credit(_)
    ));
    // Rebind the child's source port outside Play while keeping rights intact.
    switched.store(true, Ordering::Release);
    let _ = file.write(&[1; 32]).await;
    let err = timeout(Duration::from_secs(3), file.response())
        .await
        .expect("address change must end the non-Play transfer")
        .err()
        .expect("transfer must fail on address change");
    let reset = err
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
        reset,
        Some(u64::from(close::AGAIN)),
        "non-Play address change must close with AGAIN, got {err:?}"
    );
    timeout(Duration::from_secs(2), bulk.closed())
        .await
        .unwrap();
    forward.abort();
    for task in relay_tasks {
        task.abort();
    }

    // Revoking file rights without changing address must still close with REVOKED.
    let (bulk2, _urgent2) = child(&parent, &client, hello.run).await;
    let mut file2 = bulk2.file(&upload(4096)).await.unwrap();
    assert!(matches!(
        file2.response().await.unwrap(),
        Response::Credit(_)
    ));
    f.host.paired.write().unwrap().clients[0].perm &= !butterpollo_session::native::FILE_UPLOAD;
    let err = timeout(Duration::from_secs(3), file2.response())
        .await
        .expect("revocation must end the transfer")
        .err()
        .expect("transfer must fail when rights are revoked");
    let reset = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<ReadError>())
        .and_then(|e| match e {
            ReadError::Reset(code) => Some(code.into_inner()),
            _ => None,
        });
    assert_eq!(
        reset,
        Some(u64::from(close::REVOKED)),
        "lost rights must close with REVOKED, got {err:?}"
    );
}
