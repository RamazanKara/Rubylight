//! What a device hears from a PC whose graphics card answers nothing: why its stream ended, at
//! once, and why the next one does not start yet.

use super::*;
use butterpollo_stream::launch::{CARD_HUNG, WebRtcLaunch, WebRtcLaunchError, launch_webrtc};

/// The host's words for `field` of the paired device's `/serverinfo`.
async fn serverinfo(h: &Harness, field: &str) -> Result<String> {
    let response = h.clients[0]
        .get(format!("https://127.0.0.1:{}/serverinfo", h.ports.https))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    Ok(xml(&response, field).to_owned())
}

/// The stream's teardown waits in the driver for as long as the card hangs. Its device is told
/// before that, with the host's words to read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_ended_on_a_hung_card_tells_its_device_before_the_teardown_is_through()
-> Result<()> {
    let h = Harness::new(10_000, 1).await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    h.fixture.hold_teardown.store(true, Ordering::Release);
    session.fail("the graphics driver stopped responding");
    until("the ending reaches the client", WAIT, || {
        client.reason.load(Ordering::Acquire) != 0
    })
    .await;
    assert_eq!(client.reason.load(Ordering::Acquire), FAILED);
    assert_eq!(
        serverinfo(&h, "RustHostLastFailure").await?,
        "the graphics driver stopped responding"
    );
    until("the teardown is kept", WAIT, || {
        h.fixture.in_teardown.load(Ordering::Acquire)
    })
    .await;
    assert!(
        h.h.sessions
            .lock()
            .unwrap()
            .teardown
            .contains_key(&launch.id)
    );
    h.fixture.hold_teardown.store(false, Ordering::Release);
    drop(client);
    h.empty().await?;
    h.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_on_a_hung_card_is_refused_at_once_until_the_card_answers() -> Result<()> {
    let h = Harness::new(10_000, 1).await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    let hung = h.h.cards.silent_card(Duration::from_secs(2));
    for resume in [false, true] {
        let asked = Instant::now();
        let response = h.launch_response(0, resume).await?;
        // STILL_CLOSING takes five seconds to say so.
        assert!(asked.elapsed() < Duration::from_secs(3));
        assert!(response.contains("status_code=\"503\""), "{response}");
        let words = format!("status_message=\"{CARD_HUNG}\"");
        let said = response.replace("&apos;", "'");
        assert!(said.contains(&words), "{response}");
        assert_eq!(
            xml(&response, if resume { "resume" } else { "gamesession" }),
            "0"
        );
        // Nothing was ended or prepared for it.
        h.counts(1, 0).await?;
        assert!(!session.stopping());
    }
    // Nightjar tries again by itself after the other refusal, not after this one.
    assert!(!nightjar_policy::recovery::host_still_closing(
        503, CARD_HUNG
    ));
    drop(hung);
    h.end(&session, client).await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    h.end(&session, client).await?;
    h.finish().await
}

/// A browser is told the same, not that the PC is busy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_stream_on_a_hung_card_is_refused_with_the_same_words() -> Result<()> {
    let h = Harness::new(10_000, 1).await?;
    let hung = h.h.cards.silent_card(Duration::from_secs(2));
    let request = WebRtcLaunch {
        client: h.h.paired.read().unwrap().clients[0].clone(),
        peer: std::net::Ipv4Addr::LOCALHOST.into(),
        this_pc: false,
        guest_room: false,
        output: None,
        continue_from: None,
        pause_and_play: None,
        app_id: h.h.apps.read().unwrap()[0].id(),
        width: 1280,
        height: 720,
        fps: 60,
        hdr: false,
        audio_channels: 2,
    };
    let host = h.h.clone();
    let refused = tokio::task::spawn_blocking(move || launch_webrtc(&host, request)).await?;
    assert_eq!(
        refused.err(),
        Some(WebRtcLaunchError::Failed(CARD_HUNG.into()))
    );
    h.counts(0, 0).await?;
    // `finish` starts one more stream.
    drop(hung);
    h.finish().await
}

/// A card that is only busy, up to half a second and more, keeps nobody out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_on_a_busy_card_is_let_through() -> Result<()> {
    let h = Harness::new(10_000, 1).await?;
    let _busy = h.h.cards.silent_card(Duration::from_millis(1_900));
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    h.end(&session, client).await?;
    h.finish().await
}
