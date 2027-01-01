//! An operation's result survives a reconnect without stalling unrelated work.
use super::parity::{request, role_fixture};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

#[derive(Default)]
struct Change {
    count: AtomicUsize,
    began: Notify,
    resume: Notify,
}

fn routes(change: Arc<Change>) -> Router<Shared> {
    Router::new()
        .route(
            "/change",
            axum::routing::post(move || {
                let change = change.clone();
                async move {
                    change.count.fetch_add(1, Ordering::Relaxed);
                    change.began.notify_one();
                    change.resume.notified().await;
                    "done"
                }
            }),
        )
        .route("/session/end", axum::routing::post(|| async { "ended" }))
        .route(
            "/oversize",
            axum::routing::post(|| async { vec![0u8; 300 << 10] }),
        )
}

fn change(c: &Connection) -> tokio::task::JoinHandle<std::io::Result<Answer>> {
    let c = c.clone();
    tokio::spawn(async move { c.request(&request("POST", "/change", vec![], 1), 32).await })
}

async fn status(c: &Connection, id: u64) -> Answer {
    c.request(
        &Request {
            method: method::OPERATION,
            operation: id,
            json: b"{}".to_vec(),
            body: vec![],
        },
        0,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn end_and_status_pass_a_running_change_and_its_duplicate() {
    let f = role_fixture("owner");
    let action = Arc::new(Change::default());
    let (h, client) = setup_with(&f, routes(action.clone()));
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let first = change(&c);
    timeout(Duration::from_secs(3), action.began.notified())
        .await
        .unwrap();
    let second = change(&c);
    timeout(Duration::from_secs(3), async {
        assert_eq!(status(&c, 1).await.status, 202);
        assert_eq!(status(&c, 2).await.status, 404);
        let end = c
            .request(&request("POST", "/session/end", vec![], 2), 32)
            .await
            .unwrap();
        assert_eq!(end.body, b"ended");
        assert!(!second.is_finished());
        action.resume.notify_one();
        let reply = first.await.unwrap().unwrap();
        assert_eq!(reply.body, b"done");
        assert_eq!(second.await.unwrap().unwrap(), reply);
        assert_eq!(action.count.load(Ordering::Relaxed), 1);
        let result = status(&c, 1).await;
        assert_eq!(result.status, 200);
        assert_eq!(result.json, br#"{"status":200}"#);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn reconnect_joins_the_running_change_and_finds_a_taken_id_without_saved_bytes() {
    let f = role_fixture("owner");
    let action = Arc::new(Change::default());
    let (h, client) = setup_with(&f, routes(action.clone()));
    let addr = h.endpoint.local_addr().unwrap();
    let (c, _urgent, _) = connect(addr, &client).await;
    let first = change(&c);
    timeout(Duration::from_secs(3), action.began.notified())
        .await
        .unwrap();
    c.close(close::DONE);
    assert!(first.await.unwrap().is_err());
    let (next, _urgent, _) = connect(addr, &client).await;
    assert_eq!(status(&next, 1).await.status, 202);
    action.resume.notify_one();
    assert_eq!(change(&next).await.unwrap().unwrap().body, b"done");
    assert_eq!(status(&next, 1).await.status, 200);
    assert_eq!(action.count.load(Ordering::Relaxed), 1);
    let response = next
        .request(&request("POST", "/oversize", vec![], 2), 1 << 20)
        .await
        .unwrap();
    assert_eq!(response.body.len(), 300 << 10);
    assert_eq!(status(&next, 2).await.status, 410);
}
