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

mod copy;
