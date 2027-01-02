//! Selections at the one boundary where Moonlight may take over.
use super::*;
use rubylight_native_api::stream::{Reason, Refusal};

fn classic() -> Result<Option<Launched>, Error> {
    Ok(Some(Launched {
        game_target: None,
        targeted_quit: false,
        desktop: false,
        controllers_only: false,
        stream_address: None,
        ticket: SessionTicket::GameStream {
            rtsp_session_url: None,
        },
        warning: None,
    }))
}
fn never() -> Result<Option<Launched>, Error> {
    panic!("a second launch was attempted")
}

#[test]
fn fallback_is_pre_dispatch_automatic_only_and_keeps_a_notice() {
    let key = [42; 16];
    let result = complete(Offer::default(), Err(Failure::Offline), &key, || {
        let mut launch = classic()?.unwrap();
        launch.warning = Some(LaunchWarning {
            code: "steam_account_kept".into(),
            message: None,
        });
        Ok(Some(launch))
    })
    .unwrap()
    .unwrap();
    assert_eq!(result.warning.unwrap().code, "steam_account_kept");
    let road = classic_road(&key);
    assert_eq!(road, TIMEOUT);
    assert!(fallback_notice(Some(road)).is_some());
    assert!(fallback_notice(Some(classic_road(&key))).is_none());
    assert_eq!(fallback_notice(Some(USB.road)), Some(USB.road));
    assert!(fallback_notice(None).is_none());
    assert!(
        complete(
            Offer {
                mode: Mode::Native,
                ..Default::default()
            },
            Err(Failure::Offline),
            &[0; 16],
            never
        )
        .is_err()
    );
    let unknown = complete(Offer::default(), Err(Failure::Unknown), &[0; 16], never).unwrap_err();
    assert!(crate::http::page::may_have_changed(&unknown));
    for (status, reason) in [
        (403, Reason::Forbidden),
        (409, Reason::Conflict),
        (410, Reason::ConfirmReplacement),
        (503, Reason::NoEncoder),
        (409, Reason::Moved),
        (503, Reason::EncoderLimit),
    ] {
        let refusal = Refusal {
            reason,
            message: "as on the PC".into(),
            holding: None,
        };
        let failure = Failure::Refused(status, Box::new(refusal));
        let Err(Error::Status { code, message }) =
            complete(Offer::default(), Err(failure), &[0; 16], never)
        else {
            panic!()
        };
        assert_eq!(code, i32::from(status));
        assert_eq!(message, "as on the PC");
    }
}

#[test]
fn a_missing_offer_or_a_second_screen_cannot_start_native() {
    let (caps, mut listing, pc) = paired_listing();
    listing.capabilities.features.clear();
    let req = LaunchRequest::default();
    let launch =
        |mode, listing: &NativeCapabilities, classic: fn() -> Result<Option<Launched>, Error>| {
            super::launch(
                &pc,
                &req,
                &caps,
                Some(listing),
                Offer {
                    mode,
                    ..Default::default()
                },
                classic,
            )
        };
    assert!(launch(Mode::Native, &listing, never).is_err());
    assert_eq!(
        launch(Mode::Automatic, &listing, classic).unwrap(),
        classic().unwrap()
    );
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());
    assert_eq!(
        launch(Mode::Moonlight, &listing, classic).unwrap(),
        classic().unwrap()
    );
    for (offer, reason) in [
        (
            Offer {
                usb: true,
                ..Default::default()
            },
            USB,
        ),
        (
            Offer {
                guest: true,
                ..Default::default()
            },
            GUEST,
        ),
        (
            Offer {
                resume: true,
                ..Default::default()
            },
            RESUME,
        ),
    ] {
        super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
            .unwrap()
            .unwrap();
        assert_eq!(
            fallback_notice(Some(classic_road(&req.ri_key))),
            Some(reason.road)
        );
    }
    let req = LaunchRequest {
        other_screen: Some((720, 480)),
        ..Default::default()
    };
    assert_eq!(
        needs_classic(&req, &caps, Some(&listing), Offer::default()),
        Some(SCREENS)
    );
}

#[test]
fn plan_requires_a_common_decoder_and_keeps_the_exact_rate() {
    let caps = HostCapabilities::UNKNOWN;
    let req = LaunchRequest {
        app_id: 3,
        hdr: true,
        launch_refresh_rate_x100: 5994,
        fec: Some(FecChoice::Fixed(17)),
        ..Default::default()
    };
    let mut offer = Offer {
        formats: VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 12400,
        ..Default::default()
    };
    assert!(build(&req, &caps, offer).is_none());
    offer.server_formats |= SCM_HEVC_MAIN10;
    let launch = build(&req, &caps, offer).unwrap();
    let p = &launch.plan.pictures[0];
    assert_eq!(p.rate_millihz, 59940);
    assert_eq!(p.bitrate_kbps, 12400);
    assert_eq!(p.fec_percent, Some(17));
    assert_eq!(p.hdr, hdr::PQ);
    assert_eq!(
        (p.codec, p.bits, p.chroma),
        (codec::HEVC, 10, chroma::YUV420)
    );
    assert_eq!(launch.plan.sounds[0].codec, audio::CODEC_OPUS);
    assert!(launch.running.is_none());
}

#[test]
fn expired_local_ticket_is_never_an_rtsp_url() {
    let mut host = HostInfo {
        address: "127.0.0.1".into(),
        app_version: String::new(),
        rtsp_session_url: None,
        server_codec_mode_support: 0,
    };
    assert!(take(&host, &StreamConfig::default()).is_none());
    host.rtsp_session_url = Some(TICKET.to_owned());
    assert!(matches!(
        take(&host, &StreamConfig::default()),
        Some(Err(_))
    ));
}

#[test]
fn existing_desktop_reuses_its_app_id_and_dpi_is_windows_scale() {
    let caps = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><GameIsDesktop>1</GameIsDesktop></root>",
    )
    .unwrap();
    let req = LaunchRequest {
        app_id: 7,
        virtual_display_dpi: 125,
        ..Default::default()
    };
    let offer = Offer {
        resume: true,
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 12000,
        ..Default::default()
    };
    assert_eq!(needs_classic(&req, &caps, None, offer), None);
    let play = build(&req, &caps, offer).unwrap();
    assert_eq!(play.app_id, 7);
    assert!(!play.resume);
    assert!(play.running.is_none());
    assert!(matches!(
        play.plan.pictures[0].source,
        PictureSource::Display {
            scale_percent: Some(125),
            ..
        }
    ));
}

fn paired_listing() -> (HostCapabilities, NativeCapabilities, HostClient) {
    let caps =
        HostCapabilities::from_server_info_xml("<root><PairStatus>1</PairStatus></root>").unwrap();
    let mut listing:NativeCapabilities=serde_json::from_str(r#"{"api_version":1,"host":{"name":"RL","version":"9","unique_id":"rl"},"features":[],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#).unwrap();
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());
    (
        caps,
        listing,
        HostClient::new_unauthenticated("127.0.0.1", 1234, "test").unwrap(),
    )
}

#[test]
fn explicit_native_never_sends_special_launches_to_moonlight() {
    let (caps, listing, pc) = paired_listing();
    let req = LaunchRequest::default();
    for (request, offer, feature) in [
        (
            req.clone(),
            Offer {
                usb: true,
                ..Default::default()
            },
            USB,
        ),
        (
            req.clone(),
            Offer {
                guest: true,
                ..Default::default()
            },
            GUEST,
        ),
        (
            req.clone(),
            Offer {
                resume: true,
                ..Default::default()
            },
            RESUME,
        ),
        (
            LaunchRequest {
                other_screen: Some((720, 480)),
                ..req.clone()
            },
            Offer::default(),
            SCREENS,
        ),
        (
            LaunchRequest {
                host_display: HostDisplay::ExtendedIsolated,
                ..req.clone()
            },
            Offer::default(),
            DISPLAY,
        ),
        (
            LaunchRequest {
                speakers_only: true,
                ..req
            },
            Offer::default(),
            ROLE,
        ),
    ] {
        let result = super::launch(
            &pc,
            &request,
            &caps,
            Some(&listing),
            Offer {
                mode: Mode::Native,
                ..offer
            },
            never,
        );
        assert!(matches!(result,Err(Error::InvalidArgument(why)) if why==feature.reason));
    }
}

#[test]
fn recovery_keeps_native_until_the_pc_answers_without_the_capability() {
    let (caps, mut listing, pc) = paired_listing();
    let offer: Offer = serde_json::from_str(r#"{"resume":true,"recover_native":true}"#).unwrap();
    let req = LaunchRequest {
        ri_key: [89; 16],
        ..Default::default()
    };
    assert!(super::launch(&pc, &req, &caps, Some(&listing), offer, never).is_err());
    let timeout = complete(offer, Err(Failure::Offline), &req.ri_key, never).unwrap_err();
    assert!(crate::connect::launch::is_retryable_http_error(&timeout));
    assert!(super::launch(&pc, &req, &HostCapabilities::UNKNOWN, None, offer, never).is_err());
    listing.capabilities.features.clear();
    assert!(
        super::launch(
            &pc,
            &req,
            &caps,
            Some(&listing),
            Offer {
                mode: Mode::Native,
                ..offer
            },
            never
        )
        .is_err()
    );
    assert!(
        super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
            .unwrap()
            .is_some()
    );
    let road = classic_road(&req.ri_key);
    assert_eq!(road, OLDER_PC);
    assert!(fallback_notice(Some(road)).unwrap().contains("no longer"));
}

#[test]
fn native_input_microphone_only_does_not_require_a_decoder_or_an_app() {
    let caps =
        HostCapabilities::from_server_info_xml("<root><PairStatus>1</PairStatus></root>").unwrap();
    let req = LaunchRequest {
        mic_only: true,
        small_stream_input_only: true,
        ..Default::default()
    };
    let offer = Offer::default();
    assert_eq!(needs_classic(&req, &caps, None, offer), None);
    let voice = build(&req, &caps, offer).unwrap();
    assert!(
        voice.plan.microphone && voice.plan.pictures.is_empty() && voice.plan.sounds.is_empty()
    );
    assert_eq!(voice.app_id, 0);
    assert_eq!(
        needs_classic(
            &req,
            &caps,
            None,
            Offer {
                guest: true,
                ..offer
            }
        ),
        Some(GUEST)
    );
}

#[test]
fn access_notice_option_follows_host_capability_on_stream_and_mic_only() {
    let without =
        HostCapabilities::from_server_info_xml("<root><PairStatus>1</PairStatus></root>").unwrap();
    let with = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><AccessNoticeVersion>1</AccessNoticeVersion></root>",
    )
    .unwrap();
    let offer = Offer {
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    let req = LaunchRequest::default();
    assert!(!build(&req, &without, offer).unwrap().options.access_notice);
    assert!(build(&req, &with, offer).unwrap().options.access_notice);
    let mic = LaunchRequest {
        mic_only: true,
        small_stream_input_only: true,
        ..Default::default()
    };
    assert!(!build(&mic, &without, offer).unwrap().options.access_notice);
    assert!(build(&mic, &with, offer).unwrap().options.access_notice);
}

#[test]
fn launch_curtain_progress_option_follows_host_capability() {
    let v1 = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><LaunchCurtainVersion>1</LaunchCurtainVersion></root>",
    )
    .unwrap();
    let v2 = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><LaunchCurtainVersion>2</LaunchCurtainVersion></root>",
    )
    .unwrap();
    let offer = Offer {
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    let req = LaunchRequest {
        launch_curtain: true,
        ..Default::default()
    };
    let built_v1 = build(&req, &v1, offer).unwrap();
    assert!(built_v1.options.launch_curtain);
    assert!(!built_v1.options.launch_curtain_progress);
    let built_v2 = build(&req, &v2, offer).unwrap();
    assert!(built_v2.options.launch_curtain);
    assert!(built_v2.options.launch_curtain_progress);
    let off = build(&LaunchRequest::default(), &v2, offer).unwrap();
    assert!(!off.options.launch_curtain);
    assert!(!off.options.launch_curtain_progress);
}

#[test]
fn running_game_guests_changed_and_session_switch_follow_capabilities() {
    let bare =
        HostCapabilities::from_server_info_xml("<root><PairStatus>1</PairStatus></root>").unwrap();
    let rich = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><appversion>7.1.431.-1</appversion><RustHostVersion>8.3.2</RustHostVersion><GuestsChangedVersion>1</GuestsChangedVersion></root>",
    )
    .unwrap();
    let offer = Offer {
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    let req = LaunchRequest {
        running_game: true,
        session_switch: true,
        ..Default::default()
    };
    let built_bare = build(&req, &bare, offer).unwrap();
    assert!(built_bare.options.running_game);
    assert!(!built_bare.options.guests_changed);
    assert!(!built_bare.options.session_switch);
    let built_rich = build(&req, &rich, offer).unwrap();
    assert!(built_rich.options.running_game);
    assert!(built_rich.options.guests_changed);
    assert!(built_rich.options.session_switch);
}

#[test]
fn invalidation_follows_decoder_video_capabilities_and_skips_pyrowave() {
    use crate::stream_settings::{
        CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC, CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC,
        SCM_HEVC, SCM_PYROWAVE, VIDEO_FORMAT_H265, VIDEO_FORMAT_PYROWAVE,
    };
    let caps =
        HostCapabilities::from_server_info_xml("<root><PairStatus>1</PairStatus></root>").unwrap();
    let req = LaunchRequest::default();

    let hevc_rfi = Offer {
        formats: VIDEO_FORMAT_H265,
        server_formats: SCM_HEVC,
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    assert!(build(&req, &caps, hevc_rfi).unwrap().plan.pictures[0].invalidation);

    let hevc_only_avc_rfi = Offer {
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC,
        ..hevc_rfi
    };
    assert!(!build(&req, &caps, hevc_only_avc_rfi).unwrap().plan.pictures[0].invalidation);

    let pyrowave = Offer {
        formats: VIDEO_FORMAT_PYROWAVE,
        server_formats: SCM_PYROWAVE,
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC
            | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    assert!(!build(&req, &caps, pyrowave).unwrap().plan.pictures[0].invalidation);
}

#[test]
fn resume_without_game_target_needs_both_sides_and_falls_back_on_older_host() {
    let (caps, mut listing, pc) = paired_listing();
    let req = LaunchRequest {
        app_id: 9,
        ..Default::default()
    };
    let offer = Offer {
        resume: true,
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    // Older host listing (connection.native.v1 only) keeps the classic Moonlight road.
    assert_eq!(
        needs_classic(&req, &caps, Some(&listing), offer),
        Some(RESUME)
    );
    super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
        .unwrap()
        .unwrap();
    assert_eq!(
        fallback_notice(Some(classic_road(&req.ri_key))),
        Some(RESUME.road)
    );

    // Host advertising connection.native.resume.v1 lets native Play resume without GameTarget.
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_RESUME.into());
    assert_eq!(needs_classic(&req, &caps, Some(&listing), offer), None);
    let built = build(&req, &caps, offer).unwrap();
    assert!(built.resume);
    assert!(built.running.is_none());

    // When GameTarget IS present, native Play still sends `running: Some(target)` with `resume: false`.
    let with_target = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><currentgame>9</currentgame><GameQuitTarget>9.321cc676-7410-4bdf-bd40-ad077d399d19.1</GameQuitTarget></root>",
    )
    .unwrap();
    let targeted = build(&req, &with_target, offer).unwrap();
    assert!(!targeted.resume);
    assert!(targeted.running.is_some());
}

#[test]
fn extended_display_modes_need_both_sides_and_fall_back_on_older_host() {
    let (caps, mut listing, pc) = paired_listing();
    let offer = Offer {
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    for (host_display, expected) in [
        (HostDisplay::ExtendedPrimary, Display::ExtendedPrimary),
        (
            HostDisplay::ExtendedPrimaryIsolated,
            Display::ExtendedPrimaryIsolated,
        ),
        (HostDisplay::ExtendedIsolated, Display::ExtendedIsolated),
    ] {
        let req = LaunchRequest {
            host_display,
            ..Default::default()
        };
        // Older host listing (connection.native.v1 only) keeps the classic Moonlight road.
        assert_eq!(
            needs_classic(&req, &caps, Some(&listing), offer),
            Some(DISPLAY)
        );
        super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
            .unwrap()
            .unwrap();
        assert_eq!(
            fallback_notice(Some(classic_road(&req.ri_key))),
            Some(DISPLAY.road)
        );

        let mut newer = listing.clone();
        newer
            .capabilities
            .features
            .push(rubylight_native_api::feature::NATIVE_EXTENDED_DISPLAYS.into());
        assert_eq!(needs_classic(&req, &caps, Some(&newer), offer), None);
        let built = build(&req, &caps, offer).unwrap();
        assert!(matches!(
            built.plan.pictures[0].source,
            PictureSource::Display {
                display: Some(d),
                ..
            } if d == expected
        ));
    }
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_EXTENDED_DISPLAYS.into());
    // Unrelated render-scale fallback still stays on Moonlight when scale != 100.
    let caps_vd = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><RustHostVersion>9.0.0</RustHostVersion><VirtualDisplayAvailable>1</VirtualDisplayAvailable></root>",
    )
    .unwrap();
    let scaled = LaunchRequest {
        host_display: HostDisplay::ExtendedPrimary,
        virtual_display: true,
        virtual_display_scale: 150,
        ..Default::default()
    };
    assert_eq!(
        needs_classic(&scaled, &caps_vd, Some(&listing), offer),
        Some(DISPLAY)
    );
}

#[test]
fn virtual_display_render_scale_needs_both_sides_and_keeps_dpi_separate() {
    let (_, mut listing, pc) = paired_listing();
    let caps = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><RustHostVersion>9.0.0</RustHostVersion><VirtualDisplayCapable>1</VirtualDisplayCapable><VirtualDisplayDriverReady>1</VirtualDisplayDriverReady></root>",
    )
    .unwrap();
    let offer = Offer {
        formats: VIDEO_FORMAT_H264,
        server_formats: SCM_H264,
        bitrate_kbps: 10_000,
        ..Default::default()
    };
    let req = LaunchRequest {
        host_display: HostDisplay::Extended,
        virtual_display: true,
        virtual_display_scale: 150,
        virtual_display_dpi: 175,
        ..Default::default()
    };
    // Older host listing (without NATIVE_RENDER_SCALE) keeps the classic Moonlight road.
    assert_eq!(
        needs_classic(&req, &caps, Some(&listing), offer),
        Some(DISPLAY)
    );
    super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
        .unwrap()
        .unwrap();
    assert_eq!(
        fallback_notice(Some(classic_road(&req.ri_key))),
        Some(DISPLAY.road)
    );

    // Newer host advertising NATIVE_RENDER_SCALE sends render_scale_percent beside scale_percent.
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_RENDER_SCALE.into());
    assert_eq!(needs_classic(&req, &caps, Some(&listing), offer), None);
    let built = build(&req, &caps, offer).unwrap();
    assert!(matches!(
        built.plan.pictures[0].source,
        PictureSource::Display {
            display: Some(Display::Extended),
            scale_percent: Some(175),
            render_scale_percent: Some(150),
            ..
        }
    ));

    // Default 100% scale omits render_scale_percent on the wire.
    let unscaled = build(
        &LaunchRequest {
            virtual_display_scale: 100,
            ..req
        },
        &caps,
        offer,
    )
    .unwrap();
    assert!(matches!(
        unscaled.plan.pictures[0].source,
        PictureSource::Display {
            scale_percent: Some(175),
            render_scale_percent: None,
            ..
        }
    ));
}

#[test]
fn speakers_only_needs_both_sides_and_falls_back_on_older_host() {
    let (_, mut listing, pc) = paired_listing();
    let base_caps = HostCapabilities::from_server_info_xml(
        "<root><PairStatus>1</PairStatus><NativeApiVersion>1</NativeApiVersion></root>",
    )
    .unwrap();
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::SPEAKERS_ONLY.into());
    let caps = base_caps.with_native(&listing);
    assert!(caps.has(crate::http::Feature::SpeakersOnly));

    let req = LaunchRequest {
        role: AppRole::InputOnly,
        speakers_only: true,
        ..Default::default()
    };
    let offer = Offer::default();

    // Older host without connection.native.speakers_only.v1 stays on Moonlight.
    assert_eq!(
        needs_classic(&req, &caps, Some(&listing), offer),
        Some(ROLE)
    );
    super::launch(&pc, &req, &caps, Some(&listing), offer, classic)
        .unwrap()
        .unwrap();
    assert_eq!(
        fallback_notice(Some(classic_road(&req.ri_key))),
        Some(ROLE.road)
    );

    // Newer host with both session.speakers_only and connection.native.speakers_only.v1 uses native Play.
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_SPEAKERS_ONLY.into());
    assert_eq!(needs_classic(&req, &caps, Some(&listing), offer), None);
    let built = build(&req, &caps, offer).unwrap();
    assert_eq!(built.app_id, 0);
    assert!(built.plan.pictures.is_empty());
    assert!(!built.plan.microphone);
    assert_eq!(built.plan.sounds.len(), 1);
    assert_eq!(built.plan.sounds[0].codec, audio::CODEC_OPUS);

    // Guest or resume still cannot take speakers-only over native.
    assert_eq!(
        needs_classic(
            &req,
            &caps,
            Some(&listing),
            Offer {
                guest: true,
                ..offer
            }
        ),
        Some(GUEST)
    );
    assert_eq!(
        needs_classic(
            &req,
            &caps,
            Some(&listing),
            Offer {
                resume: true,
                ..offer
            }
        ),
        Some(ROLE)
    );
}
