//! Real guest signalling and ICE/DTLS/SRTP media on loopback. The capture
//! source emits a marker that can only be checked after depacketization.
use super::*;
use butterpollo_stream::workstation::runtime::{BrowserCommand, BrowserLink};
use butterpollo_webrtc::{
    sdp::{VideoCodec, testing},
    test_support::Ws,
};
use str0m::{
    Event, Input, Output, Rtc,
    channel::ChannelId,
    media::{KeyframeRequestKind, Mid},
    net::{Protocol, Receive},
};
use tokio::net::UdpSocket;

struct Browser {
    server: tokio::task::JoinHandle<()>,
    socket: Ws,
    generation: u64,
    link: BrowserLink,
    udp: UdpSocket,
    client: Rtc,
    control: Option<ChannelId>,
    video: Option<Mid>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Browser {
    async fn attach(s: &Setup, ticket: &wire::AttachmentTicket, role: &str) -> Self {
        testing::install_crypto();
        let issued = post_json(
            s,
            &s.connection,
            wire::BROWSER_PATH,
            request(ticket, 7, json!({"op":"issue","seconds":60})),
        )
        .await;
        assert_eq!(issued.status, StatusCode::OK);
        let exchange = web(
            s, "/work/auth",
            Some(json!({"code":issued.json()["issued"]["token"], "device_name":"Video peer", "requested_role":role, "public_key":browser_key()})),
            None,
        ).await;
        assert_eq!(exchange.status, StatusCode::OK);
        let grant = exchange.json();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = butterpollo_web::web::guest_router(s.host().clone())
            .layer(Extension(s.connection.clone()));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut socket = Ws::connect_with(
            addr,
            "/work/signal",
            "Origin: https://localhost\r\nSec-WebSocket-Protocol: rubylight.work.v1\r\n",
        )
        .await;
        sign_in_browser(
            &mut socket,
            json!({"version":2, "type":"work-authenticate", "grant_token":grant["grant_token"],
            "generation":grant["generation"],"role":role}),
        )
        .await;
        let auth = socket.expect("work-authenticated").await;
        let generation = auth["generation"].as_u64().unwrap();
        let link = BrowserLink {
            visit: auth["visit"].as_u64().unwrap(),
            connection: auth["connection"].as_u64().unwrap(),
        };
        socket.send(json!({"version":2, "type":"work-attach","generation":generation,"presentation_id":"apps"})).await;
        let offer = loop {
            let msg = socket.next().await.expect("Work media offer");
            if msg["type"] == "offer" {
                break msg;
            }
            assert_eq!(msg["type"], "audience-updated");
        };
        let sdp = offer["sdp"].as_str().unwrap();
        assert!(sdp.contains("m=video") && !sdp.contains("m=audio"));
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut client = testing::client(
            &testing::spec(VideoCodec::H264, false),
            udp.local_addr().unwrap(),
        );
        let answer = testing::answer(&mut client, sdp);
        socket
            .send(json!({"version":2, "type":"answer", "sdp":answer}))
            .await;
        Self {
            server,
            socket,
            generation,
            link,
            udp,
            client,
            control: None,
            video: None,
        }
    }

    /// The page's "Refresh picture".
    fn refresh(&mut self) {
        let control = self.control.expect("the control channel is open");
        let mut channel = self.client.channel(control).unwrap();
        assert!(
            channel
                .write(false, br#"{"type":"request-keyframe"}"#)
                .unwrap()
        );
    }

    /// What a browser sends on its own once it can't decode any more.
    fn lose_picture(&mut self) {
        let video = self.video.expect("video arrived");
        self.client
            .writer(video)
            .unwrap()
            .request_keyframe(None, KeyframeRequestKind::Pli)
            .unwrap();
    }

    /// Gets the picture of a window that never changes, whichever way it asks for it.
    async fn sees_a_window_at_rest(&mut self, source: &SyntheticVideo) {
        // The window's only picture is gone before the browser is connected.
        tokio::time::timeout(Duration::from_secs(5), async {
            while source.encoded() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the window was captured");
        let first = self.frame_after(0).await;
        self.lose_picture();
        let second = self.frame_after(first).await;
        // Asking again and again brings one picture a second at most.
        let (drawn, since) = (source.refreshes.load(Ordering::Acquire), Instant::now());
        let mut last = second;
        for _ in 0..3 {
            for _ in 0..5 {
                self.refresh();
            }
            last = self.frame_after(last).await;
        }
        let drawn = source.refreshes.load(Ordering::Acquire) - drawn;
        assert!(drawn as u64 <= since.elapsed().as_secs() + 1, "{drawn}");
    }

    async fn frame_after(&mut self, after: u64) -> u64 {
        let local = self.udp.local_addr().unwrap();
        let mut buf = vec![0; 65536];
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                match self.client.poll_output().unwrap() {
                    Output::Transmit(packet) => {
                        assert!(packet.destination.ip().is_loopback());
                        self.udp.send_to(&packet.contents, packet.destination).await.unwrap();
                    }
                    Output::Timeout(until) => {
                        let input = tokio::select! {
                            packet = self.udp.recv_from(&mut buf) => {
                                let (len, from) = packet.unwrap();
                                let recv = Receive::new(Protocol::Udp,from,local,&buf[..len]).unwrap();
                                Input::Receive(Instant::now(), recv)
                            }
                            _ = tokio::time::sleep_until(until.into()) => Input::Timeout(Instant::now()),
                        };
                        self.client.handle_input(input).unwrap();
                    }
                    Output::Event(Event::ChannelOpen(id, label)) if label == "work-control" => {
                        self.control = Some(id);
                    }
                    Output::Event(Event::MediaData(data)) => {
                        self.video = Some(data.mid);
                        if let Some(marker) = data.data.windows(24).find(|bytes| bytes.starts_with(b"rl-frame")) {
                            let number = u64::from_str_radix(std::str::from_utf8(&marker[8..]).unwrap(),16).unwrap();
                            if number > after {break number;}
                        }
                    }
                    _ => {}
                }
            }
        }).await.expect("a new, decrypted Work frame from the real WebRTC driver")
    }
}

async fn released(source: &SyntheticVideo) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while source.live() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("test window capture retired");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_viewer_receives_live_srtp_after_paired_disconnect_and_stops_on_regrant() {
    let source = Arc::new(SyntheticVideo::new(42));
    let (s, services) = setup_video_stub(vec![source.clone()]);
    let ticket = start_video_controller(&s).await;
    let mut browser = Browser::attach(&s, &ticket, "viewer").await;
    browser.frame_after(0).await;
    let st = call(&s, &s.connection, "GET", wire::STATUS_PATH, b"")
        .await
        .json();
    let result = post_json(
        &s,
        &s.connection,
        wire::SESSION_PATH,
        session_body(
            &ticket.attachment_token,
            8,
            ticket.generation,
            st["revision"].as_u64().unwrap(),
            json!({"action":"disconnect"}),
        ),
    )
    .await;
    assert_eq!(result.status, StatusCode::OK);
    let next = browser.frame_after(source.encoded()).await;
    assert!(browser.frame_after(next).await > next);
    assert_eq!((source.opened(), source.live()), (1, 1));
    let clients = std::slice::from_ref(&s.client);
    let snapshot = s.host().work_access.snapshot(clients).unwrap();
    s.host()
        .work_access
        .update(
            clients,
            host::access::Update::Grant {
                id: snapshot.devices[0].id.clone(),
                expected_revision: snapshot.revision,
                grant: host::access::Grant {
                    view: true,
                    control: true,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    while let Some(message) = browser.socket.next().await {
        assert_eq!(message["type"], "audience-updated");
    }
    released(&source).await;
    assert!(services.browser_viewer.lock().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_browser_controller_receives_srtp_on_its_fresh_holder_and_releases_capture() {
    let source = Arc::new(SyntheticVideo::new(42));
    let (s, services) = setup_video_stub(vec![source.clone()]);
    let ticket = start_video_controller(&s).await;
    let mut browser = Browser::attach(&s, &ticket, "controller").await;
    let first = browser.frame_after(0).await;
    assert!(browser.frame_after(first).await > first);
    assert_eq!(source.opened(), 1);
    assert_eq!(services.admitted.lock().unwrap().len(), 2);
    // The test socket doesn't automatically answer Ping. A media connection alone
    // must not mark the controller online until the first matching reply.
    assert_eq!(
        status_json(&s, &s.connection).await["controller"]["away"],
        true
    );
    s.host()
        .work_runtime
        .get()
        .unwrap()
        .browser(s.host(), BrowserCommand::Heartbeat(browser.link))
        .unwrap();
    let controller = &status_json(&s, &s.connection).await["controller"];
    assert_eq!(controller["device"], "Video peer");
    assert!(controller.get("away").is_none());
    let old = post_json(
        &s,
        &s.connection,
        wire::APPS_PATH,
        request(&ticket, 8, json!({"op":"list"})),
    )
    .await;
    assert!(matches!(
        old.status,
        StatusCode::CONFLICT | StatusCode::FORBIDDEN
    ));
    browser
        .socket
        .send(json!({"version":2,"type":"work-handoff","generation":browser.generation}))
        .await;
    expect_browser_handoff(&mut browser.socket, browser.generation).await;
    released(&source).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_and_browser_viewers_share_the_surviving_track_after_publisher_socket_loss() {
    let first = Arc::new(SyntheticVideo::new(42));
    let second = Arc::new(SyntheticVideo::new(43));
    let (s, _services) = setup_video_stub(vec![first.clone(), second.clone()]);
    let ticket = start_video_controller(&s).await;
    let mut publisher = WorkClient::connect(s.host(), &ticket, &s.host().identity).unwrap();
    let tracks = publisher.subscribe_tracks(1).unwrap();
    publisher.frame_on(tracks[1], 0);
    let publisher = publisher.keep_receiving();
    let (mut viewer, _, _) = join_viewer(&s, &ticket).await;
    let tracks = viewer.subscribe_tracks(1).unwrap();
    viewer.frame_on(tracks[1], 0);
    let viewer = viewer.keep_receiving();
    let mut browser = Browser::attach(&s, &ticket, "viewer").await;
    browser.frame_after(0).await;
    drop(publisher.finish());
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let st = call(&s, &s.connection, "GET", wire::STATUS_PATH, b"")
                .await
                .json();
            if st["controller"].is_null() && st["viewers"].as_array().is_some_and(|v| v.len() == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("paired and browser viewers both retained");
    browser.frame_after(second.encoded()).await;
    first.closed.store(true, Ordering::Release);
    released(&first).await;
    let mut viewer = viewer.finish();
    viewer.frame_on(tracks[1], second.encoded());
    browser.frame_after(second.encoded()).await;
    assert_eq!((first.opened(), second.opened(), second.live()), (1, 1, 1));
    drop(viewer);
    browser.frame_after(second.encoded()).await;
    browser
        .socket
        .send(json!({"version":2,"type":"work-disconnect","generation":browser.generation}))
        .await;
    released(&second).await;
}

fn window_at_rest() -> Arc<SyntheticVideo> {
    Arc::new(SyntheticVideo {
        still: true,
        ..SyntheticVideo::new(42)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_alone_sees_a_window_at_rest() {
    let source = window_at_rest();
    let (s, _services) = setup_video_stub(vec![source.clone()]);
    let ticket = start_video_controller(&s).await;
    let mut browser = Browser::attach(&s, &ticket, "viewer").await;
    browser.sees_a_window_at_rest(&source).await;
    assert_eq!(source.opened(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_beside_the_owner_and_after_them_sees_a_window_at_rest() {
    let source = window_at_rest();
    let (s, _services) = setup_video_stub(vec![source.clone()]);
    let ticket = start_video_controller(&s).await;
    let mut publisher = WorkClient::connect(s.host(), &ticket, &s.host().identity).unwrap();
    let track = publisher.subscribe_video(1).unwrap();
    publisher.frame_on(track, 0);
    let publisher = publisher.keep_receiving();
    let (mut viewer, _, _) = join_viewer(&s, &ticket).await;
    let track = viewer.subscribe_video(1).unwrap();
    viewer.frame_on(track, 0);
    let viewer = viewer.keep_receiving();
    let mut browser = Browser::attach(&s, &ticket, "viewer").await;
    browser.sees_a_window_at_rest(&source).await;

    drop(publisher.finish());
    tokio::time::timeout(Duration::from_secs(8), async {
        while !status_json(&s, &s.connection).await["controller"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the owner left");
    // Whatever the handover drew is through.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let last = browser.frame_after(0).await;
    browser.refresh();
    assert!(browser.frame_after(last).await > last);
    assert_eq!(source.opened(), 1);
    drop(viewer.finish());
}
