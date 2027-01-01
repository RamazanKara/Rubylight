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
                assert_eq!(first.into_data().unwrap().len(), CHUNK);
                disk.notified().await;
                assert_eq!(
                    axum::body::to_bytes(body, CREDIT as usize)
                        .await
                        .unwrap()
                        .len(),
                    CREDIT as usize + 1 - CHUNK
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
    upload.write(&vec![0; CREDIT as usize]).await.unwrap();
    // A credit may never run ahead of both the consumer and the allowance.
    assert!(
        timeout(Duration::from_millis(100), upload.response())
            .await
            .is_err()
    );
    next.notify_one();
    let Response::Credit(credit) = upload.response().await.unwrap() else {
        panic!()
    };
    assert_eq!((credit.offset, credit.bytes), (CREDIT, 1));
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
