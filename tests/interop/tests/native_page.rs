//! Nightjar's visible host page against both real Rubylight listeners on ephemeral loopback ports.
//! This binary owns the process-wide page. No player build enables or advertises the connection.

mod common;
#[path = "native_page/line.rs"]
mod line;
#[path = "native_page/timing.rs"]
mod timing;

use axum::{
    Router,
    extract::Request,
    middleware::{Next, from_fn},
};
use butterpollo_gamestream::{
    nvhttp::{self, test_support::Fixture},
    reconnect_harness,
};
use butterpollo_native::{Listener, listen};
use butterpollo_session::{session::Role, state::Client};
use butterpollo_stream::{paired_https, tls};
use butterpollo_web::native_api;
use nightjar_core::{
    host_page,
    http::{Feature, HostClient, HubSnapshotResult, NativeCapabilities, ServerInfo},
};
use nightjar_policy::connection::Mode;
use rubylight_native_api::{
    audio::Audio, feature, guests::SessionGuests, hub::ProfileWrite,
    monitor_switch::StreamDisplaysResponse, session::Session,
};
use std::{
    net::UdpSocket,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle};

const LOCAL: &str = "127.0.0.1:0";
const CAPS: &str = "/api/native/v1/capabilities";
const PROFILE: &str = "/api/native/v1/hub/profiles/couch";

#[derive(Default)]
struct Traffic {
    https: Mutex<Vec<String>>,
    native: Mutex<Vec<String>>,
    offer_once: AtomicBool,
    hold_status: AtomicBool,
    hold_put: AtomicBool,
    held: Notify,
    release: Notify,
}

impl Traffic {
    fn observe(self: &Arc<Self>, routes: Router, native: bool) -> Router {
        let log = self.clone();
        routes.layer(from_fn(move |request: Request, next: Next| {
            let log = log.clone();
            async move {
                // Subscription projections have no device query. Count only requests that
                // crossed the wire, including Nightjar's FETCH of the XML host status.
                let path = request.uri().path();
                let offer = !native && path == CAPS && log.offer_once.swap(false, Ordering::SeqCst);
                let put = request.method() == "PUT" && path == PROFILE;
                let status = path == "/serverinfo" && request.uri().query().is_some();
                if request.uri().query().is_some() || path == "/power-actions/v1" {
                    let calls = if native { &log.native } else { &log.https };
                    calls.lock().unwrap().push(path.into());
                }
                let response = next.run(request).await;
                if offer {
                    // Only the discovery response in this test. All measured and compared
                    // responses pass through untouched, including both capability reads.
                    assert_eq!(response.status(), 200);
                    let (mut parts, body) = response.into_parts();
                    let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                    let mut json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    let features = json["features"].as_array_mut().unwrap();
                    assert!(!features.iter().any(|f| f == feature::NATIVE_CONNECTION));
                    features.push(feature::NATIVE_CONNECTION.into());
                    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
                    return axum::response::Response::from_parts(parts, json.to_string().into());
                }
                if native
                    && (put && log.hold_put.swap(false, Ordering::SeqCst)
                        || status && log.hold_status.swap(false, Ordering::SeqCst))
                {
                    assert_eq!(response.status(), if put { 201 } else { 200 });
                    log.held.notify_one();
                    log.release.notified().await;
                }
                response
            }
        }))
    }

    fn take(&self) -> (Vec<String>, Vec<String>) {
        (
            std::mem::take(&mut *self.https.lock().unwrap()),
            std::mem::take(&mut *self.native.lock().unwrap()),
        )
    }
}

struct Host {
    native: Option<Listener>,
    https: JoinHandle<()>,
    line: line::Line,
    fixture: Fixture,
    displays: Arc<reconnect_harness::Fixture>,
    log: Arc<Traffic>,
    info: ServerInfo,
    listing: NativeCapabilities,
    pc: HostClient,
}

impl Drop for Host {
    fn drop(&mut self) {
        host_page::hide();
        self.https.abort();
        self.native.take();
        self.log.release.notify_one();
    }
}

impl Host {
    async fn new(rtt: Duration) -> Self {
        let f = Fixture::new();
        butterpollo_stream::wake::fake::Fake::new().on(&f.host);
        let displays = Arc::new(reconnect_harness::Fixture::default());
        *displays.monitor_displays.lock().unwrap() = vec![r"\\.\DISPLAY1".into()];
        f.host.set_reconnect_fixture(displays.clone());
        let identity = common::client_identity();
        f.host.paired.write().unwrap().unique_id = "interop-page".into();
        f.host.paired.write().unwrap().clients.push(Client {
            name: "Nightjar".into(),
            uuid: "page".into(),
            cert: identity.certificate_pem().into(),
            perm: u32::MAX,
            enabled: true,
            extra: [("host_control".into(), true.into())].into(),
        });
        assert!(!f.host.config.read().unwrap().native_connection());
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("native_connection".into(), "true".into());
        assert_eq!(butterpollo_native::configured_port(&f.host, 47989), None);
        let log = Arc::new(Traffic::default());
        let https_routes = log.observe(
            nvhttp::test_support::router_with(
                f.gamestream.clone(),
                true,
                Some(native_api::router()),
            ),
            false,
        );
        let tls = tls::acceptor(&f.host.identity, true).unwrap();
        let tcp = TcpListener::bind(LOCAL).await.unwrap();
        let local = tcp.local_addr().unwrap();
        let https = tokio::spawn(async move {
            loop {
                let (stream, peer) = tcp.accept().await.unwrap();
                stream.set_nodelay(true).unwrap();
                let stream = line::tcp(stream, rtt);
                tokio::spawn(tls::serve_connection(
                    stream,
                    peer,
                    local,
                    https_routes.clone(),
                    Some(tls.clone()),
                ));
            }
        });
        let line = line::Line::new(rtt);
        let pc = HostClient::new("127.0.0.1", line.base, identity)
            .unwrap()
            .with_https_port(local.port())
            .with_server_certificate_pem(&f.host.identity.certificate)
            .unwrap();
        let info = pc.server_info_https().unwrap();
        assert!(info.paired);
        let listing = pc.native_capabilities_with_files().unwrap();
        assert!(!info.capabilities.offers_native_connection(&listing));
        log.take();
        Self {
            native: None,
            https,
            line,
            fixture: f,
            displays,
            log,
            info,
            listing,
            pc,
        }
    }

    fn start(&mut self) {
        let f = &self.fixture;
        let routes = native_api::router().merge(nvhttp::native_page_routes(f.gamestream.clone()));
        let router = self
            .log
            .observe(paired_https::router(f.host.clone(), routes), true);
        let socket = UdpSocket::bind(LOCAL).unwrap();
        self.line.forward_to(socket.local_addr().unwrap());
        self.native = Some(listen(f.host.clone(), socket, Arc::new(()), router).unwrap());
        self.log.offer_once.store(true, Ordering::SeqCst);
        self.listing = self.pc.native_capabilities_with_files().unwrap();
        assert!(
            self.info
                .capabilities
                .offers_native_connection(&self.listing)
        );
        self.log.take();
    }

    fn show(&self) {
        host_page::visible(
            &self.pc,
            &self.info.capabilities,
            Some(&self.listing),
            Mode::Automatic,
        );
    }

    fn open(&self) {
        self.show();
        until(|| host_page::road() == Some("Native"));
    }

    fn polls(
        &self,
    ) -> (
        Session,
        SessionGuests,
        StreamDisplaysResponse,
        Audio,
        ServerInfo,
    ) {
        let pc = &self.pc;
        (
            pc.session().unwrap(),
            pc.session_guests().unwrap(),
            pc.session_displays().unwrap(),
            pc.audio().unwrap(),
            pc.server_info_polled(true).unwrap().0,
        )
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < end, "host page did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_host_page() {
    let mut h = Host::new(Duration::ZERO).await;
    // A host without the field leaves the new page on HTTPS.
    h.show();
    assert!(h.pc.session().is_ok());
    assert_eq!(h.log.take().0, ["/api/native/v1/session"]);
    assert_eq!(host_page::road(), Some("Moonlight"));
    // A client ignoring the offer still sees the same authenticated HTTPS responses.
    h.start();
    let pc = &h.pc;
    let initial = h.polls();
    let (polls, native) = h.log.take();
    assert_eq!(polls.len(), 5);
    assert!(native.is_empty());
    let library = pc.library().unwrap();
    let listing = pc.native_capabilities_with_files().unwrap();
    let path = pc.network_path(&h.info.capabilities).unwrap();
    let internet = h
        .info
        .capabilities
        .has(Feature::InternetPlay)
        .then(|| pc.internet_play(&h.info.capabilities).unwrap());
    let requests = pc.pairing_requests().unwrap();
    let wake = pc.wake().unwrap();
    let relay = pc
        .wake_relay()
        .map_err(|e| e.http_status().expect("host refusal"));
    let update = pc
        .host_update()
        .map_err(|e| e.http_status().expect("host refusal"));
    let work = pc
        .workstation_status()
        .map_err(|e| e.http_status().expect("host refusal"));
    let agent = pc
        .workstation_agent_status()
        .map_err(|e| e.http_status().expect("host refusal"));
    let abr = pc.abr_capabilities().unwrap();
    let power = pc.power_capabilities().unwrap();
    assert!(power.token.is_none());
    let clipboard = pc.clipboard().unwrap_err().http_status();
    assert_eq!(clipboard, Some(403));
    let (https, native) = h.log.take();
    assert!(native.is_empty());
    assert!(https.contains(&CAPS.to_owned()));

    h.open();
    assert_eq!(pc.native_capabilities_with_files().unwrap(), listing);
    assert_eq!(pc.library().unwrap(), library);
    assert_eq!(pc.network_path(&h.info.capabilities).unwrap(), path);
    if let Some(internet) = internet {
        assert!(pc.internet_play(&h.info.capabilities).unwrap() == internet);
    }
    assert_eq!(pc.pairing_requests().unwrap(), requests);
    assert!(pc.wake().unwrap() == wake);
    assert_eq!(
        pc.wake_relay()
            .map_err(|e| e.http_status().expect("host refusal")),
        relay
    );
    assert_eq!(
        pc.host_update()
            .map_err(|e| e.http_status().expect("host refusal")),
        update
    );
    assert_eq!(
        pc.workstation_status()
            .map_err(|e| e.http_status().expect("host refusal")),
        work
    );
    assert_eq!(
        pc.workstation_agent_status()
            .map_err(|e| e.http_status().expect("host refusal")),
        agent
    );
    assert_eq!(pc.abr_capabilities().unwrap(), abr);
    assert_eq!(pc.power_capabilities().unwrap(), power);
    assert_eq!(pc.clipboard().unwrap_err().http_status(), clipboard);
    let transport = nightjar_core::http::page::TRANSPORT.get().unwrap();
    until(|| transport.status(&pc.page_peer().unwrap()).is_some());
    assert!(h.polls() == initial);
    let (fallbacks, calls) = h.log.take();
    assert!(fallbacks.is_empty(), "{fallbacks:?}");
    for path in &https {
        assert!(calls.contains(path), "missing native request for {path}");
    }

    // Repeated visibility updates keep the existing page and subscriptions.
    h.open();
    until(|| {
        h.log.take();
        assert!(h.polls() == initial);
        h.log.take() == (vec![], vec![])
    });
    h.log.hold_status.store(true, Ordering::SeqCst);
    let device = h.fixture.host.paired.read().unwrap().clients[0].clone();
    let stream = h.fixture.session(device, Role::Stream);
    h.displays
        .monitor_displays
        .lock()
        .unwrap()
        .push(r"\\.\DISPLAY2".into());
    {
        let mut config = h.fixture.host.config.write().unwrap();
        config.values.insert("guest_join".into(), "ask".into());
        config
            .values
            .insert("sunshine_name".into(), "Changed".into());
    }
    h.fixture
        .host
        .page_changed(rubylight_protocol::native::record::resource::SESSION);
    h.fixture
        .host
        .page_changed(rubylight_protocol::native::record::resource::DISPLAYS);
    // Poll between the HOST change and the reply to its native FETCH.
    tokio::time::timeout(common::LOADED, h.log.held.notified())
        .await
        .unwrap();
    let during_fetch = pc.server_info_polled(true).unwrap().0;
    h.log.release.notify_one();
    until(|| {
        let Some(info) = transport.status(&pc.page_peer().unwrap()) else {
            return false;
        };
        let (session, guests, displays, audio, _) = h.polls();
        session != initial.0
            && guests != initial.1
            && displays != initial.2
            && audio != initial.3
            && info.hostname == "Changed"
    });
    let (https, native) = h.log.take();
    assert!(https.is_empty(), "unexpected HTTPS requests {https:?}");
    assert_eq!(during_fetch.hostname, initial.4.hostname);
    assert_eq!(native, ["/serverinfo"]); // HOST uses FETCH. All four JSON bodies are pushed.
    let changed = h.polls();
    assert_eq!(h.log.take(), (vec![], vec![]));

    // An explicit player check still obtains its own fresh, pinned response.
    assert_eq!(pc.server_info_refreshed(true).unwrap().0, changed.4);
    assert_eq!(h.log.take(), (vec!["/serverinfo".to_owned()], vec![]));

    h.native.take();
    until(|| host_page::road() == Some("Moonlight"));
    assert!(h.polls() == changed);
    let (https, native) = h.log.take();
    assert_eq!(https, polls);
    assert!(native.is_empty());

    // A black-holed UDP socket must not stall HTTPS while the page tries a new handshake.
    host_page::hide();
    h.line.block();
    let start = Instant::now();
    h.show();
    assert!(
        h.pc.native_capabilities_with_files()
            .unwrap()
            .capabilities
            .host
            .name
            == "Changed"
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(h.log.take().0, [CAPS]);

    // Restart the PC with the same pinned identity and newly discovered ports.
    // No sample from its old run may survive in the new page.
    let id = h.info.unique_id.clone();
    drop(stream);
    drop(h);
    let mut h = Host::new(Duration::ZERO).await;
    assert_eq!(h.info.unique_id, id);
    h.start();
    h.open();
    until(|| transport.status(&h.pc.page_peer().unwrap()).is_some());
    h.log.take();
    let fresh = h.polls();
    assert!(
        fresh.0 == initial.0
            && fresh.1 == initial.1
            && fresh.2 == initial.2
            && fresh.3 == initial.3
    );
    assert_eq!(fresh.4.hostname, initial.4.hostname);
    assert_eq!(h.log.take(), (vec![], vec![]));
    h.fixture.host.paired.write().unwrap().clients[0].perm = 1;
    until(|| {
        h.pc.session_displays()
            .is_err_and(|e| e.http_status() == Some(403))
    });
    assert_eq!(h.pc.session_guests().unwrap_err().http_status(), Some(403));
    assert_eq!(h.pc.audio().unwrap_err().http_status(), Some(403));
    h.fixture.host.paired.write().unwrap().clients[0].enabled = false;
    until(|| host_page::road() == Some("Moonlight"));
    assert!(h.pc.session().is_err());
    assert!(!h.log.take().0.is_empty());

    host_page::hide();
    {
        let mut paired = h.fixture.host.paired.write().unwrap();
        paired.clients[0].enabled = true;
        paired.clients[0].perm = u32::MAX;
    }
    h.open();
    h.log.hold_put.store(true, Ordering::SeqCst);
    let pc = h.pc.detached();
    let put = tokio::task::spawn_blocking(move || {
        pc.put_hub_profile(
            "couch",
            "0",
            &ProfileWrite {
                name: "Couch".into(),
                ..Default::default()
            },
        )
    });
    tokio::time::timeout(common::LOADED, h.log.held.notified())
        .await
        .unwrap();
    h.native.take();
    assert!(put.await.unwrap().is_err());
    h.log.release.notify_one();
    until(|| host_page::road() == Some("Moonlight"));
    let HubSnapshotResult::Modified { snapshot, .. } = h.pc.hub_snapshot(None, false).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        snapshot
            .profiles
            .iter()
            .find(|p| p.id == "couch")
            .unwrap()
            .revision,
        1
    );
    let (https, native) = h.log.take();
    assert!(!https.iter().any(|path| path == PROFILE));
    assert_eq!(native.iter().filter(|path| *path == PROFILE).count(), 1);
}

#[tokio::test]
async fn every_native_page_method_reaches_a_registered_host_handler() {
    use axum::{body::Body, http::StatusCode};
    use tower::ServiceExt;
    let f = Fixture::new();
    // An unpaired caller cannot trigger clipboard, power or application effects.
    // It must reach the handler's own admission check rather than a router fallback.
    let routes = native_api::router().merge(nvhttp::native_page_routes(f.gamestream.clone()));
    let router = paired_https::router(f.host.clone(), routes);
    for route in rubylight_native::routes::ROUTES {
        let path = route.path.replace("{id}", "test").replace("{app_id}", "1");
        let request = Request::builder()
            .method(route.method)
            .uri(format!("{path}?type=text"))
            .extension(f.connection(true))
            .extension(tls::ConnectionEnd::default())
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert!(
            !matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{} {path} returned {}",
            route.method,
            response.status()
        );
    }
}
