//! `GET /stream/doctor` and `POST /stream/doctor/apply` (`docs/native-api.md`,
//! "Stream Doctor"): which host stage lost the caller's stream time over the
//! last 30 seconds, and the session-only remedies the host applies and undoes
//! for it. Reading needs View or Launch; a remedy needs Launch and the stream's
//! ownership. The rules live in `butterpollo_session::native::doctor`; this
//! gathers what the host already measures, on request only.
use super::{Failure, Reply, caller, json, read_body, require, require_view_or_launch};
use crate::card_hdr;
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_media_policy::{
    hdr_picture::Plan,
    pipeline_rates::PipelineRates,
    stutter_report::{MIN_PICTURES, Report},
};
use butterpollo_session::{
    native::{
        LAUNCH,
        doctor::{self, Facts, HdrFacts, Refusal, Trials, XinputPad},
    },
    state::Client,
};
use butterpollo_stream::{
    launch, pc_access,
    state::{Session, Shared},
    tls::Connection,
};
use rubylight_native_api::{
    doctor::{
        DoctorAction, DoctorApplyRequest, DoctorSnapshot, EncoderFacts, HostProblem, HostStages,
        RemedyId, WINDOW_SECONDS,
    },
    error::ErrorCode,
};
use std::{
    sync::{PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

/// `GET /stream/doctor`.
pub async fn read(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    require_view_or_launch(&client)?;
    let snapshot = tokio::task::spawn_blocking(move || {
        let own = pc_access::own_streams(&h, &client.uuid);
        snapshot(
            &h,
            &client,
            client.allows(LAUNCH),
            own.first().map(|s| &**s),
        )
    })
    .await
    .map_err(|error| Failure::internal("read the stream doctor", error))?;
    Ok(json(StatusCode::OK, &snapshot))
}

/// `POST /stream/doctor/apply`: applies or undoes one remedy, then answers
/// with the snapshot after it.
pub async fn apply(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    require(&client, LAUNCH, "Launch apps")?;
    let request: DoctorApplyRequest =
        serde_json::from_slice(&read_body(request).await?).map_err(|error| {
            Failure::new(
                ErrorCode::InvalidRequest,
                format!("The body is not a Stream Doctor request: {error}."),
            )
        })?;
    let snapshot = tokio::task::spawn_blocking(move || {
        // Recheck live pairing and Launch permission right before applying a remedy.
        let client = caller(&h, &c)?;
        require(&client, LAUNCH, "Launch apps")?;
        run(&h, &client, &request)
    })
    .await
    .map_err(|error| Failure::internal("apply the stream doctor's remedy", error))??;
    Ok(json(StatusCode::OK, &snapshot))
}

fn refused(refusal: Refusal) -> Failure {
    Failure::new(refusal.code(), refusal.message())
}

fn run(
    h: &Shared,
    client: &Client,
    request: &DoctorApplyRequest,
) -> Result<DoctorSnapshot, Failure> {
    let s = pc_access::own_streams(h, &client.uuid)
        .into_iter()
        .next()
        .ok_or_else(|| refused(Refusal::NoSession))?;
    let owner = owns(&s);
    let ceiling = ceiling_kbps(h, &s);
    let mut trials = s.doctor.lock().unwrap_or_else(PoisonError::into_inner);
    let undo = request.action == DoctorAction::Undo;
    match request.remedy {
        RemedyId::BitrateStepdown => {
            // The bitrate with the launch's FEC share inside it: the step keeps the share,
            // so the encoder's rate moves by the same fifth and an undo gives back the same.
            let (live, share) = s.client_bitrate();
            let left = s.left_bitrate();
            let (kbps, set) = if undo {
                trials
                    .begin_undo(
                        owner,
                        request.remedy,
                        request.trial_id.as_deref(),
                        live,
                        ceiling,
                    )
                    .map(|(kbps, before)| (kbps, s.undo_client_bitrate_from(live, before)))
            } else {
                trials
                    .check_apply(owner, request.remedy, live, ceiling)
                    .map(|kbps| (kbps, s.set_client_bitrate_from(live, kbps, share)))
            }
            .map_err(refused)?;
            if !set {
                return Err(refused(Refusal::Moved));
            }
            launch::bitrate::client_bitrate_set(&s, kbps, kbps);
            if undo {
                trials.undone();
            } else {
                trials.applied(live, left, kbps);
            }
            tracing::info!(
                client = %client.name,
                undo,
                from_kbps = live,
                to_kbps = kbps,
                "stream doctor: bitrate step-down {}",
                if undo { "undone" } else { "applied" }
            );
        }
        RemedyId::WifiKeepAwake => {
            let live_ms = s.wifi_keepawake_ms();
            let target_ms = if undo {
                trials.begin_undo_keepawake(owner, request.trial_id.as_deref(), live_ms)
            } else {
                trials.check_apply_keepawake(owner, live_ms)
            }
            .map_err(refused)?;
            let applied_ms = s.set_wifi_keepawake_ms(target_ms);
            if undo {
                trials.undone_keepawake();
            } else {
                trials.applied_keepawake(live_ms, applied_ms);
            }
            tracing::info!(
                client = %client.name,
                undo,
                from_ms = live_ms,
                to_ms = applied_ms,
                "stream doctor: wifi keep-awake {}",
                if undo { "undone" } else { "applied" }
            );
        }
        RemedyId::Hdr10Picture => {
            let reads = s.reads_hdr10();
            if undo {
                trials.undo_hdr10(owner, request.trial_id.as_deref(), reads)
            } else {
                trials.check_apply_hdr10(owner, reads)
            }
            .map_err(refused)?;
            s.set_reads_hdr10(!undo);
            if !undo {
                trials.applied_hdr10();
            }
            tracing::info!(
                client = %client.name,
                hdr10 = !undo,
                "stream doctor: reading the game's picture as HDR10 {}",
                if undo { "undone" } else { "applied" }
            );
        }
        RemedyId::HdrDisplay => {
            let hdr = hdr_facts(h, client, &s, &trials, true);
            let saved = |error: anyhow::Error| Failure::internal("save the game's settings", error);
            if undo {
                let trial = trials
                    .check_undo_display(owner, request.trial_id.as_deref(), &hdr)
                    .map_err(refused)?;
                h.change_app(&trial.app, |app| {
                    // Without a memory the click changed nothing: it was set so before.
                    butterpollo_session::card_hdr::undo(app);
                    Ok(())
                })
                .map_err(saved)?;
                trials.undone_display();
            } else {
                let screen = trials.check_apply_display(owner, &hdr).map_err(refused)?;
                let uuid = card_hdr::running(h)
                    .and_then(|app| app.extra.get("uuid")?.as_str().map(str::to_owned))
                    .ok_or_else(|| refused(Refusal::NoDisplay))?;
                h.change_app(&uuid, |app| {
                    butterpollo_session::card_hdr::play_on(app, &screen);
                    Ok(())
                })
                .map_err(saved)?;
                trials.applied_display(uuid, screen);
            }
            tracing::info!(
                client = %client.name,
                undo,
                "stream doctor: the game's next start on the real HDR display {}",
                if undo { "undone" } else { "saved" }
            );
        }
        RemedyId::XinputPad => {
            if undo {
                trials.undo_xinput_pad(owner, request.trial_id.as_deref())
            } else {
                trials.check_apply_xinput_pad(owner, xinput_pad(h, &s, true))
            }
            .map_err(refused)?;
            h.controller_sessions.set_xinput_instead(&s.launch, !undo);
            if !undo {
                trials.applied_xinput_pad();
            }
            tracing::info!(
                client = %client.name,
                undo,
                "stream doctor: the controller type games see on this Windows {}",
                if undo { "undone" } else { "applied" }
            );
            drop(trials);
            // The answer shows the pads as they are then, so the player's line stays in its place.
            if !(h.controller_sessions).followed(&s.launch, Duration::from_secs(2)) {
                tracing::warn!("the controllers still change their type");
            }
            return Ok(snapshot(h, client, true, Some(&s)));
        }
        RemedyId::Unknown => return Err(refused(Refusal::UnknownRemedy)),
    }
    drop(trials);
    Ok(snapshot(h, client, true, Some(&s)))
}

/// The pad that works without focus, for this stream's Xbox controllers. The driver is asked for
/// it only when `asked`.
fn xinput_pad(h: &Shared, s: &Session, asked: bool) -> XinputPad {
    XinputPad {
        in_force: h.controller_sessions.xinput_instead(&s.launch),
        refusal: asked.then(no_xinput_pad).flatten(),
    }
}

/// Why this PC can't give a controller the pad that works without focus.
fn no_xinput_pad() -> Option<Refusal> {
    #[cfg(windows)]
    {
        use butterpollo_win_io::input::PrivatePads;
        if !PrivatePads::lately() {
            return Some(Refusal::NoSuchPad);
        }
        (!PrivatePads::place_free()).then_some(Refusal::XinputFull)
    }
    #[cfg(not(windows))]
    Some(Refusal::NoSuchPad)
}

/// The most a client may set on `s` now: `max_bitrate` and its codec's
/// runtime cap (PyroWave's is higher than the others').
fn ceiling_kbps(h: &Shared, s: &Session) -> u32 {
    butterpollo_media_policy::stream_policy::runtime_bitrate_kbps_for(
        &h.config.read().unwrap_or_else(PoisonError::into_inner),
        s.config.codec,
        u32::MAX,
    )
}

/// A guest watches or plays along in another device's game.
fn owns(s: &Session) -> bool {
    s.launch.guest().is_none()
}

/// What the HDR remedies need to know. Windows is asked for its displays only when one of those
/// games is on a virtual display (`asked`), or its settings were changed for it.
fn hdr_facts(h: &Shared, client: &Client, s: &Session, trials: &Trials, asked: bool) -> HdrFacts {
    let display = (asked && pc_access::may_reach_pc(h, &s.launch))
        .then(|| card_hdr::running(h))
        .flatten()
        .and_then(|app| butterpollo_session::card_hdr::plan(&app, &card_hdr::screens()))
        .and_then(|plan| match plan {
            Plan::PlayOn(screen) | Plan::Ready(screen) => Some(screen),
            Plan::Connect => None,
        });
    HdrFacts {
        reads_hdr10: s.reads_hdr10(),
        host_control: butterpollo_session::native::host_control(client),
        display,
        display_stands: trials.display_trial().is_some_and(|trial| {
            card_hdr::app(h, &trial.app)
                .is_some_and(|app| butterpollo_session::card_hdr::stands(&app, &trial.screen))
        }),
    }
}

/// The caller's snapshot; `may_change` is its Launch permission.
fn snapshot(h: &Shared, client: &Client, may_change: bool, s: Option<&Session>) -> DoctorSnapshot {
    let Some(s) = s else {
        let idle = Facts {
            session_active: false,
            owner: false,
            may_change,
            ceiling_kbps: 0,
            live_keepawake_ms: 0,
            encoder: None,
            stages: None,
            problems: Vec::new(),
            hdr: HdrFacts::default(),
            xinput_pad: XinputPad::default(),
        };
        return doctor::snapshot(idle, &Default::default());
    };
    let mode = s.stream_mode();
    let encoder = EncoderFacts {
        backend: s
            .encoder
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
        codec: butterpollo_media_policy::timing_record::codec_name(s.config.codec).into(),
        hdr: s.hdr_active(),
        width: mode.width,
        height: mode.height,
        fps: mode.fps_millihz.saturating_add(500) / 1000,
        live_bitrate_kbps: s.bitrate.load(Ordering::Acquire),
        fec_percent: u32::try_from(s.fec_percent()).unwrap_or(u32::MAX),
    };
    let window = Duration::from_secs(WINDOW_SECONDS.into());
    let report = s
        .stats
        .stutter_recent(mode.period(), window, Instant::now());
    let rates = s.console_pipeline_rates();
    let problems = doctor::problems(&s.warnings());
    let trials = s.doctor.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = problems.contains(&HostProblem::HdrNeedsRealDisplay);
    let unseen = problems.contains(&HostProblem::XboxControllerUnseen);
    let facts = Facts {
        session_active: true,
        owner: owns(s),
        may_change,
        ceiling_kbps: ceiling_kbps(h, s),
        live_keepawake_ms: s.wifi_keepawake_ms(),
        encoder: Some(encoder),
        stages: recent_stages(&report, rates.as_ref()),
        problems,
        hdr: hdr_facts(h, client, s, &trials, asked),
        xinput_pad: xinput_pad(h, s, unseen),
    };
    doctor::snapshot(facts, &trials)
}

fn recent_stages(report: &Report, rates: Option<&PipelineRates>) -> Option<HostStages> {
    // The console samples on demand. After a long gap its first average can span more
    // than the entire diagnosis, and the wire carries no duration to tell clients that.
    let rates = rates.filter(|r| (1..=WINDOW_SECONDS * 1000).contains(&r.window_ms));
    let mut stages = doctor::stages(report, rates)?;
    // A provisional window includes even the first few pictures. Keep their counters,
    // but wait for the same minimum as the video thread before naming a bottleneck.
    if stages.pictures < MIN_PICTURES as u64 {
        stages.dominant_stage = None;
    }
    Some(stages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_media_policy::stutter_report::{Picture, Totals};
    use rubylight_native_api::doctor::HostStage;

    #[test]
    fn provisional_pictures_need_a_baseline_before_naming_a_stage() {
        let period = Duration::from_millis(16);
        let mut pictures = [Picture::default(); MIN_PICTURES];
        pictures[0] = Picture::new(0, 0, 20_000, 0, 0);
        let mut totals = Totals::default();
        assert!(recent_stages(&totals.report(), None).is_none());
        totals.add(&pictures[..MIN_PICTURES - 1], period);
        let sparse = recent_stages(&totals.report(), None).unwrap();
        assert_eq!(sparse.late_pictures, 1);
        assert_eq!(sparse.lost_us.encode, 20_000);
        assert_eq!(sparse.dominant_stage, None);
        totals.add(&pictures[MIN_PICTURES - 1..], period);
        let ready = recent_stages(&totals.report(), None).unwrap();
        assert_eq!(ready.dominant_stage, Some(HostStage::Encode));
    }

    #[test]
    fn expired_capture_stall_and_old_rates_do_not_mask_sender_pacing() {
        let period = Duration::from_millis(16);
        let mut pictures = [Picture::default(); MIN_PICTURES];
        pictures[0] = Picture::new(50_000, 0, 0, 0, 0);
        let mut totals = Totals::default();
        totals.add(&pictures, period);
        let old = totals.report();
        assert_eq!(
            recent_stages(&old, None).unwrap().dominant_stage,
            Some(HostStage::Capture)
        );
        assert!(recent_stages(&old.since(&old), None).is_none());
        pictures[0] = Picture::new(0, 0, 0, 0, 12_000);
        totals.add(&pictures, period);
        let recent = totals.report().since(&old);
        let mut rates = PipelineRates {
            window_ms: WINDOW_SECONDS * 1000 + 1,
            output_mhz: Some(0),
            ..Default::default()
        };
        let stages = recent_stages(&recent, Some(&rates)).unwrap();
        assert_eq!(stages.dominant_stage, Some(HostStage::Send));
        assert_eq!(stages.lost_us.capture, 0);
        assert!(stages.pipeline_rates.is_none());
        rates.window_ms = 1000;
        let fresh = recent_stages(&recent, Some(&rates)).unwrap();
        assert_eq!(fresh.pipeline_rates.unwrap().output_mhz, Some(0));
    }
}
