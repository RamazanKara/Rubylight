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
            "/api/native/v1/session/close-game",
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
        .route(
            "/api/native/v1/session/end",
            axum::routing::post(|| async { "ended" }),
        )
        .route(
            "/api/native/v1/session/couch-menu",
            axum::routing::post(|| async { vec![0u8; 300 << 10] }),
        )
}

fn change(c: &Connection) -> tokio::task::JoinHandle<std::io::Result<Answer>> {
    let c = c.clone();
    tokio::spawn(async move {
        c.request(
            &request("POST", "/api/native/v1/session/close-game", vec![], 1),
            32,
        )
        .await
    })
}

async fn status(c: &Connection, id: u64) -> Answer {
    c.request(
        &Request {
            method: method::OPERATION,
            operation: id,
            json: b"{}".to_vec(),
            body: vec![],
        },
        256 << 10,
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
            .request(
                &request("POST", "/api/native/v1/session/end", vec![], 2),
                32,
            )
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
        assert_eq!(result.body, b"done");
        assert_eq!(
            serde_json::from_slice::<Value>(&result.json).unwrap()["status"],
            200
        );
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
        .request(
            &request("POST", "/api/native/v1/session/couch-menu", vec![], 2),
            1 << 20,
        )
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

#[tokio::test]
async fn rights_loss_or_shutdown_cancels_the_detached_handler_before_its_effect() {
    for stopping in [false, true] {
        let f = role_fixture("owner");
        let waiting = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (gone, cancelled) = tokio::sync::oneshot::channel();
        let marker = Arc::new(std::sync::Mutex::new(Some(gone)));
        let entered = waiting.clone();
        let resume = release.clone();
        let routes = Router::new().route(
            "/api/native/v1/session/close-game",
            axum::routing::post(move || {
                let marker = marker.lock().unwrap().take().unwrap();
                let entered = entered.clone();
                let resume = resume.clone();
                async move {
                    entered.notify_one();
                    resume.notified().await;
                    marker.send(()).unwrap();
                }
            }),
        );
        let (h, client) = setup_with(&f, routes);
        let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        let running = change(&c);
        timeout(Duration::from_secs(3), waiting.notified())
            .await
            .unwrap();
        c.close(close::DONE);
        assert!(running.await.unwrap().is_err());
        if stopping {
            h.shutdown().await;
        } else {
            f.host.paired.write().unwrap().clients.clear();
        }
        assert!(
            timeout(Duration::from_secs(3), cancelled)
                .await
                .unwrap()
                .is_err()
        );
    }
}

#[tokio::test]
async fn a_get_cannot_publish_after_global_access_changes() {
    let f = role_fixture("owner");
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (begin, resume) = (started.clone(), release.clone());
    let target = "/api/native/v1/session";
    let routes = Router::new().route(
        target,
        axum::routing::get(move || {
            let (begin, resume) = (begin.clone(), resume.clone());
            async move {
                begin.notify_one();
                resume.notified().await;
                "private"
            }
        }),
    );
    let (h, client) = setup_with(&f, routes);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let device = c.clone();
    let pending =
        tokio::spawn(async move { device.request(&request("GET", target, vec![], 0), 64).await });
    timeout(Duration::from_secs(3), started.notified())
        .await
        .unwrap();
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("guest_join".into(), "off".into());
    release.notify_one();
    assert!(pending.await.unwrap().is_err());
    assert_eq!(call(&c, method::IDENTIFY, json!({})).await.status, 200);
}

#[tokio::test]
async fn unpairing_forgets_the_operation_and_projection_even_after_disconnect() {
    use rubylight_native::wire::record::{State, resource};
    let f = role_fixture("owner");
    let value = Arc::new(AtomicUsize::new(0));
    let current = value.clone();
    let routes = Router::new()
        .route(
            "/api/native/v1/session",
            axum::routing::get(move || {
                let n = current.load(Ordering::Acquire);
                async move { n.to_string() }
            }),
        )
        .route(
            "/api/native/v1/session/end",
            axum::routing::post(|| async { "done" }),
        );
    let (h, client) = setup_with(&f, routes);
    let addr = h.endpoint.local_addr().unwrap();
    let first = f.host.paired.read().unwrap().clients[0].clone();
    for index in 0..=1 {
        let (c, _urgent, _) = connect(addr, &client).await;
        assert_eq!(status(&c, 42).await.status, 404);
        let write = request("POST", "/api/native/v1/session/end", vec![], 42);
        assert_eq!(c.request(&write, 32).await.unwrap().status, 200);
        assert_eq!(status(&c, 42).await.body, b"done");
        call(
            &c,
            method::SUBSCRIBE,
            json!({"resources":[resource::SESSION]}),
        )
        .await;
        let mut state = c.accept().await.unwrap();
        let mut data = vec![];
        let State::Changed { revision, json, .. } =
            State::decode(state.read_record(&mut data).await.unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(revision, 1);
        assert_eq!(json, index.to_string().as_bytes());
        c.close(close::DONE);
        if index == 0 {
            f.host.paired.write().unwrap().clients.clear();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            value.store(1, Ordering::Release);
            f.host.paired.write().unwrap().clients.push(first.clone());
        }
    }
}

#[tokio::test]
async fn operation_waits_for_a_typed_reply_without_rerunning_the_write() {
    let f = role_fixture("owner");
    let action = Arc::new(Change::default());
    let (h, client) = setup_with(&f, routes(action.clone()));
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let original = change(&c);
    timeout(Duration::from_secs(3), action.began.notified())
        .await
        .unwrap();
    let finish = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        action.resume.notify_one();
    };
    let (answer, ()) = tokio::join!(status(&c, 1), finish);
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body, original.await.unwrap().unwrap().body);
    assert_eq!(action.count.load(Ordering::Acquire), 1);
}
