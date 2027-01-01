//! `/usb/setup`: who may press Set up on this PC, when, and what each refusal says.
use super::*;
use butterpollo_stream::usb_forward::test_support::{FakeVhci, broken_driver, installed};
use rubylight_native_api::{
    capabilities::Capabilities,
    usb::{UsbHostState, UsbSetup},
};

const PATH: &str = "/usb/setup";

fn ready_pc(perm: u32) -> Setup {
    let s = Setup::with(perm);
    s.host().usb.set_vhci(installed());
    s
}
fn answer(s: &Setup, usb: Option<bool>) {
    let extra = &mut s.host().paired.write().unwrap().clients[0].extra;
    match usb {
        Some(answer) => extra.insert("allow_usb".into(), answer.into()),
        None => extra.remove("allow_usb"),
    };
}
async fn post_body(s: &Setup, body: &str) -> Reply {
    send(
        &s.f,
        true,
        &s.connection,
        "POST",
        &format!("{PREFIX}{PATH}"),
        Some("application/json"),
        body,
    )
    .await
}
fn is_on(s: &Setup) -> bool {
    s.host().config.read().unwrap().usb_forwarding()
}
async fn read(s: &Setup) -> UsbSetup {
    let reply = s.get(PATH).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    serde_json::from_slice(&reply.body).unwrap()
}
async fn state(s: &Setup) -> UsbHostState {
    let caps: Capabilities = serde_json::from_slice(&s.get("/capabilities").await.body).unwrap();
    let setup = read(s).await;
    let told = caps.usb.expect("a PC that takes USB devices says so");
    assert_eq!((told.version, told.state), (3, setup.state));
    setup.state
}
/// Presses Set up; the refusal must leave the PC as it was.
async fn refused(s: &Setup, status: u16, code: &str) -> Reply {
    let before = is_on(s);
    let reply = s.post(PATH).await;
    reply.assert_error(status, code);
    assert_eq!(is_on(s), before, "a refusal changes nothing");
    reply
}

#[tokio::test]
async fn one_press_is_enough_where_the_driver_is_there() {
    let s = ready_pc(u32::MAX);
    assert_eq!(state(&s).await, UsbHostState::NeedsSetup);
    let reply = s.post(PATH).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(
        serde_json::from_slice::<UsbSetup>(&reply.body)
            .unwrap()
            .state,
        UsbHostState::Ready
    );
    assert_eq!(state(&s).await, UsbHostState::Ready);
    // Saved, as Settings does it.
    let saved = std::fs::read_to_string(&s.host().config_path).unwrap();
    assert!(saved.contains("usb_forwarding = enabled"), "{saved}");
}

#[tokio::test]
async fn an_installation_goes_on_after_the_answer() {
    let s = Setup::with(u32::MAX);
    let (pc, _) = FakeVhci::new(false);
    let (ends, installs) = std::sync::mpsc::channel();
    *pc.installs.lock().unwrap() = Some(installs);
    s.host().usb.set_vhci(pc);
    let reply = s.post(PATH).await;
    assert_eq!(reply.status, StatusCode::ACCEPTED, "{}", reply.text());
    assert_eq!(state(&s).await, UsbHostState::SettingUp);
    ends.send((
        broken_driver(),
        Err(anyhow::anyhow!("the package is damaged")),
    ))
    .unwrap();
    let mut last = read(&s).await;
    for _ in 0..500 {
        if last.state != UsbHostState::SettingUp {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        last = read(&s).await;
    }
    assert_eq!(last.state, UsbHostState::NeedsSetup);
    assert_eq!(last.error.as_deref(), Some("the package is damaged"));
}

#[tokio::test]
async fn an_unpaired_device_is_refused() {
    let s = ready_pc(u32::MAX);
    let mut stranger = s.connection.clone();
    stranger.certificate = Some(unused_test_identity(s.host()).der);
    api(&s.f, &stranger, "POST", PATH)
        .await
        .assert_error(403, "not_paired");
    assert!(!is_on(&s));
}

#[tokio::test]
async fn a_device_without_keyboard_and_mouse_or_with_the_owners_no_is_refused() {
    let s = ready_pc(butterpollo_session::state::LATER_DEVICE_PERMISSION);
    assert_eq!(state(&s).await, UsbHostState::NotAllowed);
    refused(&s, 403, "usb_disabled").await;
    // The owner's yes is enough without them.
    answer(&s, Some(true));
    assert_eq!(s.post(PATH).await.status, StatusCode::OK);

    let s = ready_pc(u32::MAX);
    answer(&s, Some(false));
    assert_eq!(state(&s).await, UsbHostState::NotAllowed);
    refused(&s, 403, "usb_disabled").await;
}

#[tokio::test]
async fn a_guest_is_refused_even_with_the_owners_yes() {
    let s = ready_pc(u32::MAX);
    answer(&s, Some(true));
    s.host().paired.write().unwrap().clients[0].extra.insert(
        butterpollo_session::invites::MARKER.into(),
        serde_json::json!({"permission": "controller-keyboard-mouse", "until": u64::MAX}),
    );
    let reply = refused(&s, 403, "usb_disabled").await;
    assert!(reply.text().contains("owner's own devices"));
    assert_eq!(state(&s).await, UsbHostState::NotAllowed);
}

#[tokio::test]
async fn what_the_owner_turned_off_stays_off() {
    let s = ready_pc(u32::MAX);
    s.host()
        .config
        .write()
        .unwrap()
        .values
        .insert("usb_forwarding".into(), "disabled".into());
    assert_eq!(state(&s).await, UsbHostState::Off);
    let reply = refused(&s, 403, "usb_disabled").await;
    assert_eq!(reply.json()["error"]["setting"], "usb_forwarding");
}

#[tokio::test]
async fn a_running_stream_is_not_disturbed() {
    let s = ready_pc(u32::MAX);
    let _stream = s.streaming();
    let reply = refused(&s, 409, "host_in_use").await;
    assert!(reply.text().contains("Parity device"), "{}", reply.text());
}

#[tokio::test]
async fn parameters_are_refused() {
    let s = ready_pc(u32::MAX);
    for body in [r#"{"driver":"C:\\evil.inf"}"#, "[]", "1", "now"] {
        post_body(&s, body)
            .await
            .assert_error(400, "invalid_request");
        assert!(!is_on(&s), "{body}");
    }
    let reply = post_body(&s, "{}").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
}

#[tokio::test]
async fn a_pc_whose_administrator_installs_drivers_is_left_alone() {
    let s = Setup::with(u32::MAX);
    let (pc, _) = FakeVhci::new(false);
    pc.installable
        .store(false, std::sync::atomic::Ordering::Relaxed);
    s.host().usb.set_vhci(pc);
    assert_eq!(state(&s).await, UsbHostState::NeedsAdministrator);
    refused(&s, 503, "temporarily_unavailable").await;
}

#[tokio::test]
async fn a_fourth_press_within_ten_minutes_is_refused() {
    let s = ready_pc(u32::MAX);
    for _ in 0..3 {
        assert_eq!(s.post(PATH).await.status, StatusCode::OK);
        s.host()
            .config
            .write()
            .unwrap()
            .values
            .remove("usb_forwarding");
    }
    let reply = refused(&s, 503, "temporarily_unavailable").await;
    assert!(reply.text().contains("ten minutes"));
}
