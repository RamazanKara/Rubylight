#[test]
fn helper_reply_preserves_device_removal_and_accepts_older_errors() {
    let loss = crate::device_loss::DeviceLost(0x887a0006_u32 as i32);
    let reply = super::Reply::Error {
        message: "frame pool failed".into(),
        device_removed: Some(loss.0),
    };
    let json = serde_json::to_string(&reply).unwrap();
    let super::Reply::Error {
        message,
        device_removed,
    } = serde_json::from_str(&json).unwrap()
    else {
        panic!("wrong reply")
    };
    assert_eq!(
        crate::device_loss::DeviceLost::from_error(&super::helper_error(message, device_removed)),
        Some(loss)
    );
    let old = r#"{"type":"Error","message":"capture unavailable"}"#;
    let super::Reply::Error {
        message,
        device_removed,
    } = serde_json::from_str(old).unwrap()
    else {
        panic!("wrong reply")
    };
    assert!(
        crate::device_loss::DeviceLost::from_error(&super::helper_error(message, device_removed))
            .is_none()
    );
}
/// A display that moves while the helper opens is captured anew there. The host would take the
/// helper's end for a PC without this capture and stream with Desktop Duplication.
#[test]
fn a_display_moving_before_the_first_picture_does_not_end_the_helper() {
    use super::worker::unless_moved;
    use crate::capture::wgc::DisplayMoved;
    let mut reopened = 0;
    let moved = Err::<Option<u8>, _>(anyhow::Error::from(DisplayMoved).context("WGC"));
    let arrived = unless_moved(moved, || {
        reopened += 1;
        Ok(())
    });
    assert_eq!((arrived.unwrap(), reopened), (None, 1));

    let never = || unreachable!("only a move opens it again");
    assert_eq!(unless_moved(Ok(Some(7)), never).unwrap(), Some(7));
    let gone = Err::<Option<u8>, _>(anyhow::anyhow!("the captured display is gone"));
    assert!(unless_moved(gone, never).is_err());
}
use super::*;
#[test]
fn positive_mutex_wait_codes_never_grant_access_to_incomplete_pixels() {
    assert!(acquired_status(HRESULT(0)).unwrap());
    assert!(!acquired_status(HRESULT(WAIT_TIMEOUT.0 as i32)).unwrap());
    assert!(acquired_status(HRESULT(WAIT_ABANDONED.0 as i32)).is_err());
    assert!(acquired_status(HRESULT::from_win32(ERROR_ACCESS_DENIED.0)).is_err());
}
#[test]
fn slots_bound_outstanding_frames_and_reject_stale_or_duplicate_messages() {
    let mut slots = Slots::default();
    for slot in 0..SLOTS {
        slots.publish(slot, slot as u64 + 1).unwrap();
    }
    let next = SLOTS as u64 + 1;
    assert!(slots.publish(0, next).is_err());
    assert!(slots.publish(SLOTS, next).is_err());
    assert!(slots.release(SLOTS).is_err());
    slots.release(0).unwrap();
    assert!(slots.release(0).is_err());
    assert!(slots.publish(0, next - 1).is_err());
    slots.publish(0, next).unwrap();
    assert!(slots.busy.iter().all(|busy| *busy));
}
#[test]
fn pending_capture_preserves_final_update_until_a_slot_returns() {
    let mut slots = Slots::default();
    for slot in 0..SLOTS {
        slots.publish(slot, slot as u64 + 1).unwrap();
    }
    let mut pending = None;
    assert!(frame_for_slot(&mut pending, Some(5), slots.busy.iter().any(|busy| !busy)).is_none());
    for _ in 0..10 {
        assert!(frame_for_slot(&mut pending, None, slots.busy.iter().any(|busy| !busy)).is_none());
    }
    slots.release(0).unwrap();
    assert_eq!(
        frame_for_slot(&mut pending, None, slots.busy.iter().any(|busy| !busy)),
        Some(5)
    );
    assert!(pending.is_none());
    assert!(frame_for_slot(&mut pending, None, true).is_none());
}
#[test]
fn pending_capture_replaces_old_updates_without_growing_a_queue() {
    let mut pending = None;
    let mut previous = std::sync::Weak::new();
    for update in 1..=10 {
        let frame = Arc::new(update);
        let current = Arc::downgrade(&frame);
        assert!(frame_for_slot(&mut pending, Some(frame), false).is_none());
        assert!(previous.upgrade().is_none());
        assert_eq!(current.strong_count(), 1);
        previous = current;
    }
    let frame = frame_for_slot(&mut pending, None, true).unwrap();
    assert_eq!(*frame, 10);
    assert!(pending.is_none());
    drop(frame);
    assert!(previous.upgrade().is_none());
}
/// The retired `compute_queue_realtime` never reaches the helper, while the
/// active `amd_realtime_gpu_priority` setting is forwarded cleanly.
#[test]
fn helper_is_not_given_the_retired_realtime_setting() {
    let source = Config::parse(
        "adapter_name = AMD\ncompute_queue_realtime = true\namd_realtime_gpu_priority = true\n",
    )
    .unwrap();
    let filtered = capture_config(&source);
    assert_eq!(filtered.values.len(), 2);
    assert!(!filtered.values.contains_key("compute_queue_realtime"));
    assert!(filtered.boolean("amd_realtime_gpu_priority", false));
}
/// The helper makes the capture's device itself, so it has to know the setting (#315).
#[test]
fn helper_is_told_the_capture_gpu_priority() {
    let source = Config::parse("capture_gpu_priority = false\n").unwrap();
    assert!(!capture_config(&source).boolean("capture_gpu_priority", true));
}
#[test]
fn helper_receives_only_capture_settings_and_no_host_secrets_or_commands() {
    let source = Config::parse("adapter_name = AMD\nwgc_high_rate_capture = true\nwgc_drain_to_newest = true\nwgc_helper_streaming_scope = true\ncredentials_file = secret\nprep_cmd = run-something\nport = 47989\nwgc_user_helper = true\n").unwrap();
    let filtered = capture_config(&source);
    assert_eq!(filtered.values.len(), 4);
    assert_eq!(filtered.get("adapter_name", ""), "AMD");
    assert!(filtered.boolean("wgc_high_rate_capture", false));
    assert!(filtered.boolean("wgc_drain_to_newest", false));
    assert!(filtered.boolean("wgc_helper_streaming_scope", false));
    let message = Request::Start {
        version: VERSION,
        name: "display".into(),
        hdr: true,
        config: filtered,
        wake: 0x1234,
        window: None,
        refused_before: false,
        gpu: (0x10ae5, 0),
    };
    let encoded = serde_json::to_vec(&message).unwrap();
    assert!(encoded.len() < crate::user_helper::MESSAGE_LIMIT);
    let decoded: Request = serde_json::from_slice(&encoded).unwrap();
    assert!(matches!(decoded, Request::Start { hdr: true, .. }));
    assert!(
        serde_json::from_str::<Request>(r#"{"type":"Release","slot":0,"command":"run"}"#).is_err()
    );
}
#[test]
fn a_window_rides_the_start_message_and_displays_send_what_they_did() {
    let start = |window| Request::Start {
        version: VERSION,
        name: r"\\.\DISPLAY1".into(),
        hdr: false,
        config: Config::default(),
        wake: 7,
        window,
        refused_before: false,
        gpu: (0x10ae5, 0),
    };
    // A display's start message has no window key, as before.
    let display = serde_json::to_string(&start(None)).unwrap();
    assert!(!display.contains("window"), "{display}");
    let Request::Start { window, .. } = serde_json::from_str(&display).unwrap() else {
        panic!("not a start message");
    };
    assert_eq!(window, None);
    let game = serde_json::to_string(&start(Some(0x2056c))).unwrap();
    let Request::Start { window, name, .. } = serde_json::from_str(&game).unwrap() else {
        panic!("not a start message");
    };
    assert_eq!((window, name.as_str()), (Some(0x2056c), r"\\.\DISPLAY1"));
}
#[test]
fn shared_descriptors_must_match_the_supported_bounded_texture_contract() {
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: 1920,
        Height: 1080,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0)
            as u32,
        ..Default::default()
    };
    assert!(validate_texture(&desc, 1920, 1080, desc.Format.0).is_ok());
    assert!(validate_texture(&desc, 16385, 1080, desc.Format.0).is_err());
    assert!(validate_texture(&desc, 1920, 1081, desc.Format.0).is_err());
    desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 as u32;
    assert!(validate_texture(&desc, 1920, 1080, desc.Format.0).is_err());
}

/// #56: a game resized its window just after the helper's first frame; the
/// helper ended and took its handles along, and the stream ended on "Access
/// is denied" alone. The helper's own error says why.
#[test]
fn textures_that_did_not_open_report_the_helpers_own_error() {
    let denied = || anyhow::anyhow!("Access is denied. (0x80070005)");
    let cards = ("Card A (00000000:00010ae5)", "Card B (00000000:00010b0c)");
    let resized = super::Reply::Error {
        message: "the game window was resized from 1920x1080 to 2400x1080; reopening its capture"
            .into(),
        device_removed: None,
    };
    assert_eq!(
        format!(
            "{:#}",
            super::helper_ended(denied(), vec![super::Reply::Alive, resized], true, cards)
        ),
        "WGC helper: the game window was resized from 1920x1080 to 2400x1080; reopening its capture"
    );
    assert_eq!(
        format!(
            "{:#}",
            super::helper_ended(denied(), Vec::new(), true, cards)
        ),
        "WGC helper exited before its textures were opened: Access is denied. (0x80070005)"
    );
    assert_eq!(
        format!(
            "{:#}",
            super::helper_ended(denied(), Vec::new(), false, cards)
        ),
        "WGC helper textures did not open (the host is on Card A (00000000:00010ae5), the helper on Card B (00000000:00010b0c)): Access is denied. (0x80070005)"
    );
}
#[test]
fn helper_learns_whether_an_app_window_draws_the_pointer_but_not_its_match_rules() {
    let source = Config::parse(
        "capture_window = window\ncapture_window_exe = game.exe\ncapture_window_title = Game\n",
    )
    .unwrap();
    let filtered = capture_config(&source);
    assert_eq!(filtered.values.len(), 1);
    assert!(crate::capture::window_cursor(&filtered));
    assert!(!crate::capture::window_client(&filtered));
    assert!(!crate::capture::window_cursor(&capture_config(
        &Config::default()
    )));
    // What part of the window is copied comes with it; the crop runs in the
    // helper because the host reads its textures in place.
    let source = Config::parse("capture_window = window\ncapture_window_frame = client\n").unwrap();
    let filtered = capture_config(&source);
    assert_eq!(filtered.values.len(), 2);
    assert_eq!(
        filtered.get(butterpollo_media_policy::app_window::FRAME, ""),
        "client"
    );
    assert!(crate::capture::window_client(&filtered));
    let source = Config::parse("wgc_cursor_capture = false\n").unwrap();
    let filtered = capture_config(&source);
    assert!(!filtered.boolean("wgc_cursor_capture", true));
}

#[test]
fn set_cursor_capture_request_round_trips() {
    for enabled in [false, true] {
        let json = serde_json::to_string(&Request::SetCursorCapture { enabled }).unwrap();
        let decoded: Request = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            decoded,
            Request::SetCursorCapture { enabled: v } if v == enabled
        ));
    }
}

/// #516: a laptop with two graphics cards. The host names its card, so the helper has none to
/// choose; the start message of another version is refused by its version, not by its shape.
#[test]
fn the_start_message_names_the_hosts_card() {
    let start = Request::Start {
        version: VERSION,
        name: r"\\.\DISPLAY2".into(),
        hdr: false,
        config: Config::default(),
        wake: 7,
        window: Some(0x2056c),
        gpu: (0x10ae5, -1),
        refused_before: false,
    };
    let Request::Start { gpu, .. } =
        serde_json::from_str(&serde_json::to_string(&start).unwrap()).unwrap()
    else {
        panic!("not a start message");
    };
    assert_eq!(gpu, (0x10ae5, -1));
    let old =
        r#"{"type":"Start","version":3,"name":"d","hdr":false,"config":{"values":{}},"wake":7}"#;
    let Request::Start { version, .. } = serde_json::from_str(old).unwrap() else {
        panic!("not a start message");
    };
    assert_ne!(version, VERSION);
}

/// One end of a helper pipe inside this process.
struct End(
    std::sync::Mutex<std::sync::mpsc::Sender<Vec<u8>>>,
    std::sync::Mutex<std::sync::mpsc::Receiver<Vec<u8>>>,
);
impl End {
    fn pair() -> (Self, Self) {
        let (to_helper, from_host) = std::sync::mpsc::channel();
        let (to_host, from_helper) = std::sync::mpsc::channel();
        (
            Self(to_helper.into(), from_helper.into()),
            Self(to_host.into(), from_host.into()),
        )
    }
}
impl HelperPipe for End {
    fn connected(&self, _pid: u32) -> Result<bool> {
        Ok(true)
    }
    fn send_bytes(&self, bytes: &[u8]) -> Result<()> {
        Ok(self.0.lock().unwrap().send(bytes.to_vec())?)
    }
    fn receive_bytes(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.1.lock().unwrap().try_recv().ok())
    }
}

/// #516: the host on another card than the one the helper would choose, as on a laptop with two.
/// Windows' software card stands in for the second one. The helper's textures open on the host's
/// card, and a device on the other card is refused them as the report's log says.
#[test]
#[ignore = "opens a brief WGC session on the signed-in user's desktop"]
fn the_helper_captures_on_the_hosts_card() -> Result<()> {
    let _com = ComGuard::new()?;
    let name = crate::capture::primary_display().context("no display")?;
    // SAFETY: the factory is a live COM object; WARP's adapter and its description are owned.
    let warp = unsafe {
        CreateDXGIFactory1::<IDXGIFactory4>()?
            .EnumWarpAdapter::<IDXGIAdapter1>()?
            .GetDesc1()?
            .AdapterLuid
    };
    let host = Device::for_display_on(&name, (warp.LowPart, warp.HighPart))?;
    let other = Device::for_display(&name, "", "")?;
    ensure!(host.luid()? != other.luid()?, "the display is on WARP");
    // SAFETY: a new event nobody else closes: the helper owns it, as the host's duplicate.
    let wake =
        unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, None)? };
    let (pipe, helper) = End::pair();
    pipe.send_json(&Request::Start {
        version: VERSION,
        name,
        hdr: false,
        config: Config::default(),
        wake: wake.0 as u64,
        window: None,
        refused_before: false,
        gpu: host.luid()?,
    })?;
    let helper = std::thread::spawn(move || super::worker::worker(&helper));
    let (handles, helper_card) = loop {
        match pipe.receive_json::<Reply>()? {
            Some(Reply::Ready { handles, gpu, .. }) => break (handles, gpu),
            Some(_) => bail!("no textures"),
            None if helper.is_finished() => {
                return helper
                    .join()
                    .unwrap()
                    .and_then(|()| bail!("the helper ended"));
            }
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    };
    let open = |gpu: &Device| -> windows::core::Result<ID3D11Texture2D> {
        // SAFETY: the helper keeps its texture's handle open until it is told to stop.
        unsafe {
            gpu.device
                .cast::<ID3D11Device1>()?
                .OpenSharedResource1(windows::Win32::Foundation::HANDLE(handles[0] as *mut _))
        }
    };
    let (on_host, on_other) = (open(&host), open(&other));
    pipe.send_json(&Request::Stop)?;
    helper.join().unwrap()?;
    println!("host on {}, helper on {helper_card}", card(&host));
    println!("the host's card: {:?}", on_host.as_ref().err());
    println!("the other card: {:?}", on_other.as_ref().err());
    assert_eq!(helper_card, card(&host));
    on_host?;
    assert_eq!(
        on_other.unwrap_err().code(),
        windows::Win32::Foundation::E_INVALIDARG
    );
    Ok(())
}
