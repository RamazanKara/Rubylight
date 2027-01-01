//! Differential check against the pre-migration readers. Keep the old open-ended
//! option map here only. Requests go through the HTTP query decoder, including
//! repeated keys. Admission order and error texts are covered by order_tests.
use super::*;
use butterpollo_media_policy::{
    audio_dsp::Choice,
    display_policy::{self, HostDisplay},
    extensions::{self, FecChoice},
    hdr_calibration::HdrCalibrationVolume,
};
use butterpollo_stream::launch::steps::parse_launch_mode_rate;
use std::collections::BTreeMap;

fn compare(client: &Client, query: &str) {
    let uri = format!("/launch?{query}").parse().unwrap();
    let Query(args) = Query::<Args>::try_from_uri(&uri).unwrap();
    let request = request(&args);
    let launch = butterpollo_stream::launch::steps::build_launch(
        std::net::Ipv4Addr::LOCALHOST.into(),
        &request,
        client.clone(),
        42,
        Role::InputOnly,
        [0; 16],
        0,
    );
    let old: BTreeMap<_, _> = args
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "rlAutoRateTicket"
                    | "rlGuest"
                    | "rlGuestRoom"
                    | "rlGuestRoomOutput"
                    | "rlReturnedFor"
            )
        })
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let get = |key: &str| old.get(key).copied();
    let on = |key: &str| get(key) == Some("1");
    let trimmed = |key: &str| get(key).map(str::trim) == Some("1");
    let options = &launch.options;
    assert_eq!(
        request.app_id,
        get("appid").and_then(|v| v.parse().ok()).unwrap_or(0)
    );
    assert_eq!(request.app_uuid.as_deref(), get("appuuid"));
    assert_eq!(request.input_only, on("input_only"));
    assert_eq!(request.remote_monitor, on("remote_monitor"));
    assert_eq!(request.pause_and_play.as_deref(), get("rlPauseAndPlay"));
    assert_eq!(
        request.replace_on_pause,
        get("rlConfirmReplace").is_some_and(|v| v != "0")
    );
    assert_eq!(
        options.confirm_replace,
        get("rlConfirmReplace").map(|v| v == "1")
    );
    assert_eq!(
        launch.rtsp_encrypted,
        get("corever").is_some_and(|v| v.parse::<u32>().unwrap_or(0) >= 1)
    );
    assert_eq!(
        launch.vrr_requested,
        on("vrr") || on("client_vrr") || on("clientVrrRequested")
    );
    assert_eq!(
        launch.requested_rate,
        get("mode")
            .and_then(|mode| mode.rsplit('x').next())
            .and_then(|s| parse_launch_mode_rate(s).ok())
            .map_or(0, |r| r.0)
    );
    assert_eq!(options.nightjar, old.keys().any(|k| k.starts_with("rl")));
    assert_eq!(launch.guest(), None);
    assert!(
        !options.guest_room && options.guest_room_output.is_none() && options.returned.is_none()
    );
    assert!(!options.resumes_game && !options.browser_on_this_pc);
    assert_eq!(launch.mic_only(), on("rlMicOnly"));
    assert_eq!(launch.speakers_only(), on("rlSpeakersOnly"));
    assert_eq!(
        launch.host_audio,
        on("rlSpeakersOnly") || on("localAudioPlayMode")
    );
    let perm = if on("rlMicOnly") || on("rlSpeakersOnly") {
        client.perm & butterpollo_session::mic::ONLY_PERMISSION
    } else {
        client.perm
    };
    assert_eq!(launch.client.perm, perm);
    assert_eq!(options.surround_params.as_deref(), get("surroundParams"));
    let mask = get("surroundAudioInfo").and_then(|v| {
        v.parse::<u32>()
            .ok()
            .or_else(|| v.parse::<i32>().ok().map(|n| n as u32))
    });
    assert_eq!(options.surround_audio_info, mask);
    let choice = |name| {
        get(name).map(|s| match s.trim() {
            "on" => Choice::On,
            "off" => Choice::Off,
            bad => Choice::Invalid(bad.to_owned()),
        })
    };
    assert_eq!(options.audio.night_mode, choice("audioNightMode"));
    assert_eq!(
        options.audio.headphone_surround,
        choice("audioHeadphoneSurround")
    );
    assert_eq!(options.usb_start.as_deref(), get("rlUsbStart"));
    assert_eq!(request.controllers.as_deref(), get("rlControllers"));
    assert_eq!(
        request.stock_controllers,
        butterpollo_stream::controller_sessions::stock_bitmap_spec(
            get("gcmap"),
            get("remoteControllersBitmap"),
            get("psmap")
        )
    );
    assert_eq!(
        options.gamepad,
        rubylight_protocol::gamepad_override::parse_gamepad_choice(get("rlGamepad"))
    );

    let display = &options.display;
    assert_eq!(
        display.host.as_ref().and_then(|v| v.as_ref().ok()).copied(),
        get(HostDisplay::PARAMETER).and_then(HostDisplay::parse)
    );
    assert_eq!(
        display.virtual_display,
        get("virtualDisplay").map(|v| v != "0")
    );
    assert_eq!(display.monitor.as_deref(), get("rlLaunchMonitor"));
    assert_eq!(display.unique_id.as_deref(), get("uniqueid"));
    assert_eq!(
        display.render_scale,
        get("scaleFactor").and_then(|s| s.parse().ok())
    );
    assert_eq!(
        display.screen_change,
        get("rlScreenChange").map(|s| s == "1")
    );
    assert_eq!(
        display.other_screen,
        get("rlOtherScreen").and_then(butterpollo_media_policy::screen_change::parse_size)
    );
    assert_eq!(display.calibration, HdrCalibrationVolume::parse_launch(get));
    let scale = get("rlDisplayScale")
        .map(|s| {
            s.trim()
                .parse::<u32>()
                .ok()
                .filter(|n| display_policy::DISPLAY_SCALES.contains(n))
                .map(i64::from)
                .ok_or(())
        })
        .transpose();
    assert_eq!(
        display_policy::client_display_scale(display.scale.as_ref()).map_err(|_| ()),
        scale
    );
    assert_eq!(launch.ten_bit_sdr_requested(), get("hdrMode") == Some("0"));
    assert_eq!(request.hdr == Some(true), on("hdrMode"));
    assert_eq!(
        options.enhancements.hdr.value(),
        butterpollo_media_policy::nvidia_enhance::launch_choice(get("rlRtxHdr"))
    );
    assert_eq!(
        options.enhancements.video.value(),
        butterpollo_media_policy::nvidia_enhance::launch_choice(get("rlRtxVideo"))
    );
    let ext = options.extensions;
    assert_eq!(ext.party_audio, trimmed("rlPartyAudio"));
    assert_eq!(ext.motion_cover, on("rlMotionCover"));
    assert_eq!(ext.launch_curtain, on("rlLaunchCurtain"));
    assert_eq!(ext.launch_curtain_progress, on("rlCurtainProgress"));
    assert_eq!(ext.running_game, on("rlRunningGame"));
    assert_eq!(ext.input_repeat, trimmed("rlInputRepeat"));
    assert_eq!(ext.clipboard_sync, on("rlClipboardSync"));
    assert_eq!(ext.access_notice, on("rlAccessNotice"));
    assert_eq!(ext.guests_changed, on("rlGuestsChanged"));
    assert_eq!(ext.session_switch, on("rlSessionSwitch"));
    assert_eq!(ext.ltr_ack, trimmed("rlLtrAck"));
    let fec = get("rlFecPercentage").map_or(Some(FecChoice::Host), FecChoice::parse);
    assert_eq!(ext.fec.choice().ok(), fec);
    let switch = |key, default| match get(key) {
        None => Some(default),
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    assert_eq!(
        extensions::hdr_dynamic_choice(options.hdr_dynamic).ok(),
        switch("rlHdrDynamic", true)
    );
    assert_eq!(
        butterpollo_media_policy::rate_change::launch_choice(options.rate_change).ok(),
        switch("rlRateChange", false)
    );

    use butterpollo_stream::auto_rate::Path;
    let check = (|| {
        Some((
            get("rlAutoRateKbps")?.parse::<u32>().ok()?,
            get("rlAutoRateLink")?.parse::<u32>().ok()?,
            match get("rlAutoRatePath")? {
                "local" => Path::Local,
                "remote" => Path::Remote,
                "mobile" => Path::Mobile,
                _ => return None,
            },
            args.get("rlAutoRateTicket"),
        ))
    })();
    assert_eq!(
        request
            .auto_rate
            .as_ref()
            .map(|v| (v.wanted_kbps, v.link_mbps, v.path, v.ticket.as_ref())),
        check
    );
    // Only the inputs read by commands before the host adds its own values.
    let mut process = args.clone();
    process.retain(|key, value| match key.as_str() {
        "mode" | "scaleFactor" | "gcmap" | "psmap" | "surroundAudioInfo" | "surroundParams" => true,
        "hdrMode" | "localAudioPlayMode" | "sops" => value == "1",
        _ => false,
    });
    assert_eq!(request.process_args(), process);
}

/// The same start in plain values: `compare` above reads the choices below with the
/// readers the host itself uses, so it cannot see one of them change its answer.
#[test]
fn a_full_start_in_plain_values() {
    use butterpollo_media_policy::{
        display_policy::{Arrangement, DisplayScale},
        extensions::{LaunchFec, LaunchSwitch},
    };
    let read = |query: &str| {
        let uri = format!("/launch?{query}").parse().unwrap();
        let Query(args) = Query::<Args>::try_from_uri(&uri).unwrap();
        request(&args)
    };
    for (query, expected) in [
        ("", false),
        ("rlAccessNotice=1", true),
        ("rlAccessNotice=2", false),
    ] {
        assert_eq!(read(query).extensions.access_notice, expected);
    }
    let full = read(
        "appid=7&mode=1920x1080x59.940&gcmap=0&remoteControllersBitmap=3&psmap=2&rlGamepad=+VHF_DS5+&rlFecPercentage=auto&hostDisplay=Physical&rlDisplayScale=+125+&rlOtherScreen=1920x1080&rlHdrMinMillinits=1&rlHdrPeakNits=800&rlHdrMaxFallNits=400&rlRtxHdr=1&rlRtxVideo=0&rlRateChange=1&audioNightMode=+off+&audioHeadphoneSurround=on",
    );
    assert_eq!(full.app_id, 7);
    assert_eq!(full.mode.as_deref(), Some("1920x1080x59.940"));
    assert_eq!(parse_launch_mode_rate("59.940").unwrap().0, 59_940);
    assert_eq!(full.stock_controllers.as_deref(), Some("0:1:0:0,1:2:0:0"));
    assert_eq!(full.gamepad, Some("vhf_ds5"));
    assert_eq!(full.extensions.fec, LaunchFec::Chosen(FecChoice::Auto));
    assert_eq!(full.display.host, Some(Ok(HostDisplay::Physical)));
    assert_eq!(full.display.scale, Some(DisplayScale::Percent(125)));
    assert_eq!(full.display.other_screen, Some((1920, 1080)));
    assert_eq!(
        full.display.calibration,
        Some(HdrCalibrationVolume {
            min_millinits: 1,
            peak_nits: 800,
            max_fall_nits: 400,
        })
    );
    assert_eq!(full.enhancements.hdr, LaunchSwitch::On);
    assert_eq!(full.enhancements.video, LaunchSwitch::Off);
    assert_eq!(full.rate_change, LaunchSwitch::On);
    assert_eq!(full.audio.night_mode, Some(Choice::Off));
    assert_eq!(full.audio.headphone_surround, Some(Choice::On));

    let bad = read("hostDisplay=+Beside+me+&rlDisplayScale=+120+&rlFecPercentage=x&rlGamepad=auto");
    // The log line and the refusal name the value as the device sent it.
    assert_eq!(bad.display.host, Some(Err(" Beside me ".to_owned())));
    assert_eq!(
        display_policy::client_display_scale(bad.display.scale.as_ref())
            .unwrap_err()
            .to_string(),
        "invalid rlDisplayScale \" 120 \": Windows offers [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500] percent"
    );
    assert_eq!(
        bad.extensions.fec.choice().unwrap_err().to_string(),
        "invalid rlFecPercentage"
    );
    assert_eq!(bad.gamepad, None);
    assert_eq!(
        read("hostDisplay=Extended-Primary").display.host,
        Some(Ok(HostDisplay::Virtual(Arrangement::Primary)))
    );
}

#[test]
fn the_typed_launch_matches_the_old_map_readers() {
    let fixture = butterpollo_stream::state::test_support::Fixture::new();
    let client = fixture.client(u32::MAX);
    compare(&client, "");
    let keys = "appid appuuid input_only remote_monitor rlMicOnly rlSpeakersOnly rlPauseAndPlay rlConfirmReplace rlUsbStart vrr client_vrr clientVrrRequested localAudioPlayMode corever mode hostDisplay virtualDisplay rlLaunchMonitor uniqueid rlDisplayScale scaleFactor rlScreenChange rlOtherScreen rlHdrMinMillinits rlHdrPeakNits rlHdrMaxFallNits hdrMode rlHdrDynamic rlRtxHdr rlRtxVideo rlFecPercentage rlPartyAudio rlMotionCover rlRunningGame rlInputRepeat rlClipboardSync rlLaunchCurtain rlCurtainProgress rlGuestsChanged rlSessionSwitch rlLtrAck sops audioNightMode audioHeadphoneSurround surroundAudioInfo surroundParams rlControllers gcmap remoteControllersBitmap psmap rlGamepad rlRateChange rlAutoRateKbps rlAutoRateLink rlAutoRatePath rlAutoRateTicket rlGuest rlGuestRoom rlGuestRoomOutput rlReturnedFor rlBrowserOnThisPc rlResumesGame rlFuture unknown clientName clientUuid";
    for key in keys.split_whitespace() {
        for value in [
            "",
            "0",
            "1",
            "%201%20",
            "-1",
            "bad",
            "2",
            "150",
            "4294967296",
        ] {
            compare(&client, &format!("{key}={value}"));
            compare(&client, &format!("{key}=1&{key}={value}&other=1"));
        }
    }
    for query in [
        "rlDisplayScale=+125+&hostDisplay=virtual&rlOtherScreen=1920x1080&rlScreenChange=1&rlHdrMinMillinits=1&rlHdrPeakNits=800&rlHdrMaxFallNits=400",
        "mode=1920x1080x59.940&gcmap=0&remoteControllersBitmap=3&psmap=2&rlGamepad=+VHF_DS5+&rlFecPercentage=auto",
        "audioNightMode=+off+&audioHeadphoneSurround=on&surroundAudioInfo=-163643380",
        "surroundAudioInfo=4294967295&rikeyid=-2147483648&rlConfirmReplace=0",
        "rlGuest=1&rlGuestRoom=1&rlGuestRoomOutput=x&rlReturnedFor=y&rlAutoRateTicket=z",
        "rlFecPercentage=x&rlHdrDynamic=x&rlRateChange=x&rlDisplayScale=x",
    ] {
        compare(&client, query);
    }
    for path in ["local", "mobile", "remote", "", "bad"] {
        for rate in ["28284", "", "bad", "-1", "4294967296"] {
            compare(
                &client,
                &format!(
                    "rlAutoRatePath={path}&rlAutoRateKbps={rate}&rlAutoRateLink=0&rlAutoRateTicket=old&rlAutoRateTicket=new"
                ),
            );
        }
    }
}
