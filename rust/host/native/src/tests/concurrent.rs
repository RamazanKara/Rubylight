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

#[tokio::test]
async fn cancelling_a_stream_ends_its_operation_without_cancelling_the_connection() {
    let f = role_fixture("owner");
    let action = Arc::new(Change::default());
    let (h, client) = setup_with(&f, routes(action.clone()));
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let first = change(&c);
    timeout(Duration::from_secs(3), action.began.notified())
        .await
        .unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    timeout(Duration::from_secs(3), async {
        while status(&c, 1).await.status == 202 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status(&c, 1).await.status, 410);
    assert_eq!(change(&c).await.unwrap().unwrap().status, 410);
    assert_eq!(action.count.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn one_large_reply_per_device_leaves_room_for_other_devices_and_small_requests() {
    let f = role_fixture("owner");
    let waiting = Arc::new(tokio::sync::Semaphore::new(0));
    let resume = Arc::new(Notify::new());
    let entered = waiting.clone();
    let go = resume.clone();
    const LIBRARY: &str = "/api/native/v1/library";
    let routes = Router::new().route(
        LIBRARY,
        axum::routing::get(move || {
            let go = go.clone();
            let entered = entered.clone();
            async move {
                entered.add_permits(1);
                go.notified().await;
                "done"
            }
        }),
    );
    let (h, client) = setup_with(&f, routes);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let mut tasks = tokio::task::JoinSet::new();
    let second = super::second_device(&f);
    let (other, _other_urgent, _) = connect(h.endpoint.local_addr().unwrap(), &second).await;
    for c in [c.clone(), other] {
        tasks.spawn(async move { c.request(&request("GET", LIBRARY, vec![], 0), 32).await });
    }
    timeout(Duration::from_secs(3), async {
        let _both = waiting.acquire_many(2).await.unwrap();
        assert!(
            c.request(&request("GET", LIBRARY, vec![], 0), 32)
                .await
                .is_err()
        );
        assert_eq!(call(&c, method::IDENTIFY, json!({})).await.status, 200);
        resume.notify_waiters();
        while let Some(answer) = tasks.join_next().await {
            assert_eq!(answer.unwrap().unwrap().body, b"done");
        }
    })
    .await
    .unwrap();
}
