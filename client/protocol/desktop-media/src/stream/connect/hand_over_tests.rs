//! A reconnect over a stream that is still open ([`hand_over`]), against a PC on loopback: when the
//! old stream ends, as the PC sees it.

use super::replace_tests::launch_plan;
use super::*;
use crate::stream::hand_over::HandOver;
use crate::stream::{Teardown, spawn_background_checked};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// `/serverinfo` of a PC at the HTTPS port `port` that runs the game.
fn runs_the_game(port: u16) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>{port}</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>9</currentgame><state>SUNSHINE_SERVER_BUSY</state><RustHostVersion>8.1.6</RustHostVersion></root>"#
    )
}

/// A paired PC that runs the game. It answers `/resume` with `reply`, and says for each one whether
/// the old stream was open.
fn pc(
    reply: &'static str,
    old_ended: Arc<AtomicBool>,
) -> (LaunchPlan, std::sync::mpsc::Receiver<bool>) {
    let mut plan = launch_plan();
    let certificate = CertificateDer::from(plan.identity.certificate_der().to_vec());
    let key = PrivatePkcs8KeyDer::from(plan.identity.private_key_pkcs8().to_vec());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![certificate], PrivateKeyDer::Pkcs8(key))
    .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let info = runs_the_game(port);
    let (asked, resumes) = channel();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket.unwrap());
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && tls.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head);
            let body = if head.starts_with("GET /serverinfo") {
                info.as_str()
            } else if head.starts_with("GET /resume") {
                let _ = asked.send(!old_ended.load(Ordering::Acquire));
                reply
            } else {
                r#"<root status_code="404" status_message="Not found"/>"#
            };
            let _ = write!(
                tls,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    plan.resume = true;
    plan.reconnecting = true;
    plan.info.https_port = port;
    plan.record.unique_id = "uid".into();
    plan.record.address = "127.0.0.1".into();
    plan.record.https_port = port;
    plan.record.server_certificate = Some(plan.identity.certificate_pem().to_owned());
    (plan, resumes)
}

/// The old stream, which `stop`s once it is let go.
fn old_stream(hand_over: &HandOver, stop: impl FnOnce() + Send + 'static) -> Teardown {
    let hand_over = hand_over.clone();
    spawn_background_checked(move || {
        hand_over.wait(Duration::from_secs(60));
        stop();
        true
    })
}

#[test]
fn the_pc_has_the_next_request_before_the_old_stream_ends() {
    let ended = Arc::new(AtomicBool::new(false));
    let (mut plan, resumes) = pc(
        r#"<root status_code="200"><resume>1</resume><sessionUrl0>rtsp://127.0.0.1:9</sessionUrl0></root>"#,
        ended.clone(),
    );
    let shared = Shared::new(Arc::new(|| {}), 2);
    let interrupt = Interrupt::default();
    let hand_over = HandOver::default();
    // This start is left as the old stream ends: no session follows in a test.
    let (left, ends) = (interrupt.clone(), ended.clone());
    let old = old_stream(&hand_over, move || {
        ends.store(true, Ordering::Release);
        left.interrupt();
    });
    plan.hand_over = Some(hand_over.clone());
    shared.previous.keep(hand_over, vec![old]);

    let error = run::connect(&mut plan, shared.clone(), &interrupt)
        .err()
        .expect("the start was left");
    assert_eq!(
        resumes.try_recv(),
        Ok(true),
        "the PC still had the old stream: {}",
        error.message
    );
    assert!(
        ended.load(Ordering::Acquire),
        "it ended once the PC answered"
    );
    assert!(shared.previous.end().is_none());
}

#[test]
fn the_old_stream_outlives_a_refusal_that_is_tried_again() {
    let ended = Arc::new(AtomicBool::new(false));
    let (mut plan, resumes) = pc(
        r#"<root status_code="503" status_message="The previous stream is still closing. Try again in a few seconds."/>"#,
        ended.clone(),
    );
    let shared = Shared::new(Arc::new(|| {}), 2);
    let hand_over = HandOver::default();
    let ends = ended.clone();
    let old = old_stream(&hand_over, move || ends.store(true, Ordering::Release));
    plan.hand_over = Some(hand_over.clone());
    plan.recovery = Some(recovery::Backoff::default());
    shared.previous.keep(hand_over, vec![old]);

    for _ in 0..2 {
        let error = run::connect(&mut plan, shared.clone(), &Interrupt::default())
            .err()
            .expect("the PC refuses");
        assert!(error.retryable, "{}", error.message);
        assert_eq!(resumes.try_recv(), Ok(true), "{}", error.message);
    }
    assert!(!ended.load(Ordering::Acquire), "the PC still sees a stream");
    let mut old = shared.previous.end().expect("the old stream");
    assert!(old[0].join_until(Instant::now() + Duration::from_secs(10)));
    assert!(ended.load(Ordering::Acquire));
}

#[test]
fn a_later_reconnect_takes_over_from_nothing() {
    let mut plan = launch_plan();
    plan.resume = true;
    plan.hand_over = Some(HandOver::default());
    assert!(
        rejoin(plan, AppRole::Stream)
            .expect("a plan")
            .hand_over
            .is_none()
    );
}
