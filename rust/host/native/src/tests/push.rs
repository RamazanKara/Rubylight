//! Real paired GETs, the subscribed form of each, and a grant changing mid-read.
use super::{parity::role_fixture, *};
use axum::{body::to_bytes, http::StatusCode, routing::get};
use rubylight_native::{
    push::{RESOURCES, Subscribed, path},
    wire::record::{self, State, reason, resource},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

async fn subscribe(c: &Connection, method: u16, ids: &[u16]) -> Subscribed {
    let reply = call(c, method, json!({"resources":ids})).await;
    assert_eq!(reply.status, 200);
    serde_json::from_slice(&reply.json).unwrap()
}

async fn state(c: &Connection) -> Stream {
    let s = timeout(Duration::from_secs(4), c.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.kind(), stream::STATE);
    s
}

async fn receive<'a>(s: &mut Stream, data: &'a mut Vec<u8>) -> State<'a> {
    State::decode(
        timeout(Duration::from_secs(4), s.read_record(data))
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn each_initial_state_equals_the_same_devices_get_or_is_refused() {
    for role in ["owner", "guest", "restricted"] {
        let f = role_fixture(role);
        // Even a manually set switch and an active test listener cannot advertise the feature.
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("native_connection".into(), "true".into());
        assert_eq!(configured_port(&f.host, 47989), None);
        let routes = native_api::router().route("/serverinfo", get(|| async { "<root/>" }));
        let https = paired_https::router(f.host.clone(), routes.clone());
        let (h, client) = setup_with(&f, routes);
        let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        let mut ids = RESOURCES.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        ids.extend([resource::CLIPBOARD, u16::MAX]);
        let result = subscribe(&c, method::SUBSCRIBE, &ids).await;
        let mut accepted = std::collections::BTreeMap::new();
        for &(id, target) in RESOURCES {
            let get = Http::get(target)
                .extension(f.connection(true))
                .extension(tls::ConnectionEnd::default())
                .body(Body::empty())
                .unwrap();
            let reply = https.clone().oneshot(get).await.unwrap();
            if reply.status().is_success() {
                let body = to_bytes(reply.into_body(), 1 << 20).await.unwrap();
                if id == resource::ACCESS {
                    let cap: Value = serde_json::from_slice(&body).unwrap();
                    assert!(
                        !cap["features"]
                            .as_array()
                            .unwrap()
                            .contains(&json!("connection.native.v1"))
                    );
                }
                accepted.insert(id, body);
            }
        }
        assert_eq!(
            result.accepted,
            accepted.keys().copied().collect::<Vec<_>>(),
            "{role}"
        );
        assert_eq!(
            result
                .refused
                .iter()
                .map(|r| r.resource)
                .collect::<Vec<_>>(),
            ids.into_iter()
                .filter(|id| !accepted.contains_key(id))
                .collect::<Vec<_>>(),
            "{role}"
        );
        let mut state = state(&c).await;
        let mut data = vec![];
        for (id, body) in accepted {
            let State::Changed {
                resource,
                flags,
                revision,
                json,
            } = receive(&mut state, &mut data).await
            else {
                panic!()
            };
            assert_eq!(resource, id, "{role}");
            assert!(revision > 0);
            if id == resource::HOST || body.len() + 15 > record::MAX_STATE {
                assert_eq!((flags, json), (record::FETCH, &[][..]));
            } else {
                assert_eq!(flags, 0);
                assert!(json == body.as_ref(), "{role}: resource {id} differs");
            }
        }
    }
}

#[tokio::test]
async fn one_change_is_pushed_and_confirmed_on_resubscribe_then_unsubscribe_stops_it() {
    let f = role_fixture("owner");
    let value = Arc::new(AtomicUsize::new(0));
    let source = value.clone();
    let route = Router::new().route(
        path(resource::SESSION).unwrap(),
        get(move || {
            let n = source.load(Ordering::Acquire);
            async move {
                if n == 2 {
                    " ".repeat(record::MAX_STATE + 1)
                } else {
                    n.to_string()
                }
            }
        }),
    );
    let (h, client) = setup_with(&f, route);
    let addr = h.endpoint.local_addr().unwrap();
    let (c, _urgent, _) = connect(addr, &client).await;
    let ids = [resource::SESSION];
    let reply = subscribe(&c, method::SUBSCRIBE, &[resource::SESSION, resource::HOST]).await;
    assert_eq!(reply.accepted, ids);
    assert_eq!(reply.refused[0].resource, resource::HOST);
    let mut state = state(&c).await;
    let mut data = vec![];
    for (n, revision) in [(0, 1), (1, 2), (1, 2), (2, 3)] {
        if n == 1 && value.load(Ordering::Relaxed) == n {
            subscribe(&c, method::SUBSCRIBE, &ids).await;
        }
        value.store(n, Ordering::Release);
        let State::Changed {
            flags,
            revision: actual,
            json,
            ..
        } = receive(&mut state, &mut data).await
        else {
            panic!()
        };
        assert_eq!(actual, revision);
        if n == 2 {
            assert_eq!((flags, json), (record::FETCH, &[][..]));
        } else {
            assert_eq!(json, n.to_string().as_bytes());
        }
    }
    assert_eq!(subscribe(&c, method::UNSUBSCRIBE, &ids).await.accepted, ids);
    value.store(3, Ordering::Release);
    assert!(
        timeout(Duration::from_millis(650), state.read_record(&mut data))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn no_queued_projection_survives_loss_of_a_right() {
    let f = role_fixture("owner");
    let count = Arc::new(AtomicUsize::new(0));
    let began = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (calls, enter, resume) = (count.clone(), began.clone(), release.clone());
    let route = Router::new().route(
        path(resource::GUESTS).unwrap(),
        get(move || {
            let n = calls.fetch_add(1, Ordering::Relaxed);
            let enter = enter.clone();
            let resume = resume.clone();
            async move {
                match n {
                    0 => (StatusCode::OK, "[]"),
                    1 => {
                        enter.notify_one();
                        resume.notified().await;
                        (StatusCode::OK, "[1]")
                    }
                    _ => (StatusCode::FORBIDDEN, "{}"),
                }
            }
        }),
    );
    let (h, client) = setup_with(&f, route);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    subscribe(&c, method::SUBSCRIBE, &[resource::GUESTS]).await;
    let mut state = state(&c).await;
    let mut data = vec![];
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Changed { revision: 1, .. }
    ));
    timeout(Duration::from_secs(3), began.notified())
        .await
        .unwrap();
    f.host.paired.write().unwrap().clients[0].perm = 1;
    release.notify_one();
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::SubscriptionEnded {
            resource: resource::GUESTS,
            reason: reason::NO_RIGHT
        }
    ));
    assert!(
        timeout(Duration::from_millis(650), state.read_record(&mut data))
            .await
            .is_err()
    );
}
