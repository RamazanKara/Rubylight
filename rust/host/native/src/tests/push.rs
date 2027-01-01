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
                    " ".repeat((1 << 20) + 1)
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
        f.host.page_changed(resource::SESSION);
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
    f.host.page_changed(resource::GUESTS);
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

#[tokio::test]
async fn idle_pages_only_recheck_changed_grants_and_keep_a_heartbeat_after_rights_end() {
    let f = role_fixture("owner");
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let route = Router::new().route(
        path(resource::SESSION).unwrap(),
        get(move || {
            let n = count.fetch_add(1, Ordering::Relaxed);
            async move {
                match n {
                    0 => (StatusCode::OK, "1"),
                    1 => (StatusCode::OK, "2"),
                    _ => (StatusCode::FORBIDDEN, "{}"),
                }
            }
        }),
    );
    let (h, client) = setup_with(&f, route);
    let grants = &h.service.operations.grant_checks;
    let rebuilds = &h.service.publisher.pairing_rebuilds;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(rebuilds.load(Ordering::Relaxed), 0);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    let ids = [resource::SESSION];
    assert_eq!(subscribe(&c, method::SUBSCRIBE, &ids).await.accepted, ids);
    let mut state = state(&c).await;
    let mut data = vec![];
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Changed { revision: 1, .. }
    ));
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Heartbeat
    ));
    let baseline = grants.load(Ordering::Relaxed);
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Heartbeat
    ));
    assert_eq!(grants.load(Ordering::Relaxed), baseline);
    assert_eq!(rebuilds.load(Ordering::Relaxed), 1);
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("sunshine_name".into(), "Changed".into());
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Changed { revision: 2, .. }
    ));
    assert_eq!(rebuilds.load(Ordering::Relaxed), 1);
    f.host.paired.write().unwrap().clients[0].perm = 1;
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::SubscriptionEnded {
            resource: resource::SESSION,
            reason: reason::NO_RIGHT
        }
    ));
    assert!(matches!(
        receive(&mut state, &mut data).await,
        State::Heartbeat
    ));
    let other_screen = call(
        &c,
        method::SUBSCRIBE,
        json!({"resources":ids, "second_screen":true}),
    )
    .await;
    assert_eq!(other_screen.status, 403);
    assert_eq!(calls.load(Ordering::Relaxed), 3);
    assert_eq!(rebuilds.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn ten_devices_share_one_enumeration_until_a_display_notification() {
    use butterpollo_stream::stream::reconnect_harness;
    let f = role_fixture("owner");
    let probe = Arc::new(reconnect_harness::Fixture::default());
    *probe.monitor_displays.lock().unwrap() = vec!["display-one".into()];
    f.host.set_reconnect_fixture(probe.clone());
    let (h, first) = setup(&f);
    let mut clients = vec![first];
    for index in 1..10 {
        let identity = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let mut client = f.host.paired.read().unwrap().clients[0].clone();
        client.uuid = format!("page-{index}");
        client.cert = identity.cert.pem();
        f.host.paired.write().unwrap().clients.push(client);
        let mut endpoint = endpoint(udp(), None, Arc::new(())).unwrap();
        endpoint.set_default_client_config(
            client_config(
                Identity {
                    certificate: identity.cert.der().clone(),
                    key: identity.signing_key.serialize_der().try_into().unwrap(),
                },
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        clients.push(endpoint);
    }
    let mut connections = Vec::new();
    for client in &clients {
        let (c, urgent, _) = connect(h.endpoint.local_addr().unwrap(), client).await;
        let ids = [resource::DISPLAYS];
        assert_eq!(subscribe(&c, method::SUBSCRIBE, &ids).await.accepted, ids);
        let mut state = state(&c).await;
        assert!(matches!(
            receive(&mut state, &mut vec![]).await,
            State::Changed { revision: 1, .. }
        ));
        connections.push((c, urgent, state));
        assert_eq!(probe.display_enumerations.load(Ordering::Acquire), 1);
    }
    let quiet = std::time::Instant::now();
    for (_, _, state) in &mut connections {
        assert_eq!(receive(state, &mut vec![]).await, State::Heartbeat);
    }
    assert!(quiet.elapsed() >= Duration::from_secs(1));
    assert_eq!(probe.display_enumerations.load(Ordering::Acquire), 1);
    probe
        .monitor_displays
        .lock()
        .unwrap()
        .push("display-two".into());
    f.host.page_changed(resource::DISPLAYS);
    for (_, _, state) in &mut connections {
        assert!(matches!(
            receive(state, &mut vec![]).await,
            State::Changed { revision: 2, .. }
        ));
    }
    assert_eq!(probe.display_enumerations.load(Ordering::Acquire), 2);
}

#[tokio::test]
async fn second_screen_uses_its_own_projection_and_cache() {
    let f = role_fixture("owner");
    let route = Router::new().route(
        path(resource::SESSION).unwrap(),
        get(
            |axum::Extension(peer): axum::Extension<tls::Connection>| async move {
                if peer.second_screen {
                    "second"
                } else {
                    "primary"
                }
            },
        ),
    );
    let (h, client) = setup_with(&f, route);
    for second in [false, true, false] {
        let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        let reply = call(
            &c,
            method::SUBSCRIBE,
            json!({"resources":[resource::SESSION], "second_screen":second}),
        )
        .await;
        assert_eq!(reply.status, 200);
        let mut state = state(&c).await;
        let mut data = vec![];
        let State::Changed { json, revision, .. } = receive(&mut state, &mut data).await else {
            panic!()
        };
        assert_eq!(revision, 1);
        assert_eq!(json, if second { "second" } else { "primary" }.as_bytes());
    }
}
