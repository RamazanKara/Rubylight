//! What limits a stream, from its measurements ([`Measured`]) alone: causes
//! ranked by how sure they are and how much they cost, each with the numbers it
//! rests on, what to do, and at most one setting that helps.
//!
//! The host sees the way from the game to its last packet, and the losses and
//! delays a device reports. It cannot see the device decode or show a picture.
//! When the host's part is clean the doctor says that, and where to look next;
//! it never says "all is well" about something nobody measured.
use super::{measured::Measured, privacy, tunables};
use serde::Serialize;
use std::collections::BTreeMap;

/// A stream with fewer pictures than this shows nothing.
const MIN_PICTURES: u64 = 60;
/// Late pictures that a player notices, in percent (as Nightjar's doctor:
/// `nightjar_policy::doctor_v2::HOST_LATE_PER_MILLE`).
const LATE_PERCENT: f64 = 2.;
/// Missing packets that matter, in percent (as `RECEIVE_LOSS_PERCENT` there).
const LOSS_PERCENT: f64 = 0.5;
/// A rate this far below the wanted one is a shortfall.
const SHORTFALL: f64 = 0.92;
/// A stage this large a share of the lost time is the one to blame.
const BLAME: f64 = 0.5;
/// Network waiting time a player feels.
const QUEUE_MS: f64 = 12.;
/// Bits a pixel below which HEVC and AV1 show blocks in motion, and H.264.
const THIN_BITS: f64 = 0.03;
const THIN_BITS_H264: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    Possible,
    Likely,
    Measured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The stream failed or never started.
    StreamFailed,
    /// Packets were lost on the way to the device.
    NetworkLoss,
    /// Packets wait in the network.
    NetworkDelay,
    /// The video encoder needs longer than a picture lasts.
    EncoderTooSlow,
    /// The graphics card is too busy with the game to prepare pictures.
    GraphicsCardBusy,
    /// Windows hands pictures over late or too few of them.
    CaptureLate,
    /// The PC is slow to hand packets to the network.
    SendingLate,
    /// The game draws fewer pictures than the stream could carry.
    GameSlower,
    /// Too little bitrate for the picture size.
    ThinBitrate,
    /// Whole seconds were slow, and no stage explains them.
    UnexplainedDrops,
}

/// The one setting that helps, ready for `settings_propose`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub setting: &'static str,
    pub label: String,
    pub now: String,
    pub value: String,
    pub value_means: String,
    /// The device to propose it for; all devices when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub costs: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub cause: Cause,
    pub certainty: Certainty,
    pub what: &'static str,
    /// The measurements behind it.
    pub evidence: Vec<String>,
    pub do_this: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
    /// How much it costs the player, for the order.
    #[serde(skip)]
    weight: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnosis {
    pub stream: String,
    pub device: String,
    pub running: bool,
    pub summary: String,
    /// The most likely cause first.
    pub findings: Vec<Finding>,
    /// What this PC cannot see, and what was not measured in this stream.
    pub not_measured: Vec<&'static str>,
    /// Where to look on the device.
    pub on_the_device: Vec<&'static str>,
}

/// The settings in force for the stream's device, by key.
pub type Values = BTreeMap<&'static str, String>;

struct Case<'a> {
    stream: &'a Measured,
    values: &'a Values,
    findings: Vec<Finding>,
}

impl Case<'_> {
    fn add(
        &mut self,
        cause: Cause,
        (certainty, weight): (Certainty, f64),
        what: &'static str,
        evidence: Vec<String>,
        do_this: &[&'static str],
        suggestion: Option<Suggestion>,
    ) {
        self.findings.push(Finding {
            cause,
            certainty,
            what,
            evidence,
            do_this: do_this.to_vec(),
            suggestion,
            weight,
        });
    }

    fn value(&self, setting: &str) -> &str {
        self.values.get(setting).map_or("", String::as_str)
    }

    /// `setting` set to `value`, unless it is already.
    fn suggest(
        &self,
        setting: &'static str,
        value: &str,
        costs: &'static str,
    ) -> Option<Suggestion> {
        let tunable = tunables::find(setting)?;
        let now = self.value(setting);
        if now == value {
            return None;
        }
        let device = &self.stream.device;
        Some(Suggestion {
            setting,
            label: tunable.label.clone(),
            now: tunable.in_words(now),
            value: value.to_owned(),
            value_means: tunable.in_words(value),
            device: (tunable.per_device && device != privacy::GONE_DEVICE).then(|| device.clone()),
            costs,
        })
    }

    /// A bitrate cap a quarter below what the stream ran at, in whole Mbps.
    fn lower_bitrate(&self) -> Option<Suggestion> {
        let ran = self.stream.bitrate_kbps;
        let cap = (u64::from(ran) * 3 / 4 / 1000 * 1000) as u32;
        let now = self.value("max_bitrate").parse::<u32>().unwrap_or(0);
        if cap < 5_000 || (now != 0 && now <= cap) {
            return None;
        }
        self.suggest(
            "max_bitrate",
            &cap.to_string(),
            "A softer picture in fast motion.",
        )
    }
}

pub fn diagnose(stream: &Measured, values: &Values) -> Diagnosis {
    let mut case = Case {
        stream,
        values,
        findings: Vec::new(),
    };
    failure(&mut case);
    network(&mut case);
    host_stages(&mut case);
    game(&mut case);
    bitrate(&mut case);
    unexplained(&mut case);
    let mut findings = case.findings;
    findings.sort_by(|a, b| (b.certainty.cmp(&a.certainty)).then(b.weight.total_cmp(&a.weight)));
    let enough = stream
        .pictures
        .is_some_and(|pictures| pictures >= MIN_PICTURES);
    let summary = match findings.first() {
        Some(first) if first.certainty >= Certainty::Likely => first.what.to_owned(),
        Some(first) => format!(
            "Nothing certain on this PC. {} That is only possible, not measured.",
            first.what
        ),
        None if enough => {
            "This PC's part of the stream is clean: pictures were captured, encoded and sent on time. The cause, if there still is one, is on the way to the device or on the device.".to_owned()
        }
        None => "Too little was measured to say anything. Let the stream run for a minute with the game moving, then ask again.".to_owned(),
    };
    Diagnosis {
        stream: stream.stream.clone(),
        device: stream.device.clone(),
        running: stream.running,
        summary,
        findings,
        not_measured: missing(stream, enough),
        on_the_device: device_checks(stream, enough),
    }
}

fn failure(case: &mut Case) {
    let stream = case.stream;
    let end = stream.end.as_deref().unwrap_or_default();
    if !matches!(end, "failed" | "start_failed" | "interrupted") {
        return;
    }
    let mut evidence = Vec::new();
    evidence.extend(stream.failure.clone());
    if let Some(area) = &stream.failure_area {
        evidence.push(format!("The host puts it down to: {area}."));
    }
    if evidence.is_empty() {
        evidence.push(format!("The stream's end is recorded as: {end}."));
    }
    let what = match end {
        "start_failed" => "The stream never started.",
        "interrupted" => "Rubylight itself stopped during the stream.",
        _ => "The stream ended with an error.",
    };
    let do_this: &[_] = match stream.failure_area.as_deref() {
        Some("encoder" | "driver") => &[
            "Read the known problems in the log: they name the driver or codec.",
            "Restart the PC once if the graphics driver was reset, then try again.",
        ],
        Some("capture") => &[
            "Check that the PC has a display or a virtual display to capture.",
            "Read the known problems in the log.",
        ],
        Some("network") => &[
            "Check that the device was still connected at that time: sleep, Wi-Fi roaming, a restarted router.",
        ],
        _ => &["Read the known problems in the log around the end of the stream."],
    };
    case.add(
        Cause::StreamFailed,
        (Certainty::Measured, 1000.),
        what,
        evidence,
        do_this,
        None,
    );
}

fn network(case: &mut Case) {
    let stream = case.stream;
    if let Some(loss) = stream.loss_percent.filter(|loss| *loss >= LOSS_PERCENT) {
        let mut evidence = vec![format!(
            "{loss}% of the video packets did not arrive (from {LOSS_PERCENT}% on it shows)."
        )];
        if let Some(broken) = stream.broken_pictures.filter(|broken| *broken > 0) {
            evidence.push(format!("{broken} pictures could not be repaired."));
        }
        let suggestion = if case.value("bitrate_adaptation") == "off" {
            case.suggest(
                "bitrate_adaptation",
                "on",
                "The picture gets softer while the network is bad.",
            )
        } else {
            case.lower_bitrate()
        };
        case.add(
            Cause::NetworkLoss,
            (Certainty::Measured, 100. + loss * 20.),
            "The network loses packets between this PC and the device.",
            evidence,
            &[
                "Connect the device by cable, or move it to 5 or 6 GHz Wi-Fi near the router.",
                "Connect this PC to the router by cable, not Wi-Fi.",
            ],
            suggestion,
        );
    }
    let waits = stream
        .network_queue_p95_ms
        .filter(|queue| *queue >= QUEUE_MS);
    if waits.is_none() && stream.bitrate_held_down != Some(true) {
        return;
    }
    let mut evidence = Vec::new();
    if let Some(queue) = waits {
        evidence.push(format!(
            "Packets waited up to {queue} ms in the network (95% within; from {QUEUE_MS} ms on it is felt)."
        ));
    }
    if stream.bitrate_held_down == Some(true) {
        evidence.push(format!(
            "The host lowered the bitrate to {} Mbps because the network could not keep up.",
            mbps(stream.bitrate_kbps)
        ));
    }
    let suggestion = if waits.is_some() && case.value("bitrate_adaptation") != "delay" {
        case.suggest(
            "bitrate_adaptation",
            "delay",
            "The picture gets softer while the network is busy. Needs Nightjar on the device, and a new connection.",
        )
    } else {
        case.lower_bitrate()
    };
    case.add(
        Cause::NetworkDelay,
        waits.map_or((Certainty::Likely, 20.), |queue| {
            (Certainty::Measured, 60. + queue)
        }),
        "The network is too slow or too busy for this stream.",
        evidence,
        &[
            "Look for downloads or other streams on the same network.",
            "Connect the device by cable, or move it to 5 or 6 GHz Wi-Fi near the router.",
        ],
        suggestion,
    );
}

fn host_stages(case: &mut Case) {
    let stream = case.stream;
    let Some(frame) = stream.frame_ms() else {
        return;
    };
    let late = stream
        .late_percent()
        .filter(|late| *late >= LATE_PERCENT && stream.pictures >= Some(MIN_PICTURES));
    let blamed = late
        .and(stream.lost_ms.as_ref())
        .and_then(|lost| lost.worst())
        .filter(|(_, share)| *share >= BLAME);
    let evidence = |more: Option<String>| {
        let mut lines = Vec::new();
        if let (Some(late), Some((stage, share))) = (late, blamed) {
            lines.push(format!(
                "{late}% of the pictures left this PC late; {:.0}% of the lost time was in \"{stage}\".",
                share * 100.
            ));
        }
        lines.extend(more);
        lines
    };
    let is = |name: &str| blamed.is_some_and(|(stage, _)| stage == name);
    let weight = 40. + late.unwrap_or(0.) * 4.;

    let encode = stream.encode_p95_ms.filter(|ms| *ms >= frame);
    if encode.is_some() || is("encode") {
        let faster = match stream.encoder.as_deref() {
            Some("nvenc") => case.suggest("nvenc_preset", "1", "Slightly less detail."),
            Some("amf") => case.suggest("amd_quality", "speed", "Slightly less detail."),
            _ => None,
        };
        let suggestion = faster.or_else(|| {
            (u64::from(stream.width) * u64::from(stream.height) > 2560 * 1440)
                .then(|| {
                    case.suggest(
                        "max_stream_resolution",
                        "2560x1440",
                        "A less sharp picture on all devices with a larger screen.",
                    )
                })
                .flatten()
        });
        case.add(
            Cause::EncoderTooSlow,
            (
                Certainty::Measured,
                weight + encode.map_or(0., |ms| ms / frame * 20.),
            ),
            "The video encoder needs longer than a picture lasts.",
            evidence(encode.map(|ms| {
                format!(
                    "Encoding took up to {ms} ms (95% within); at {} fps there are {:.1} ms for a picture.",
                    stream.fps, frame
                )
            })),
            &[
                "Lower the frame rate or resolution on the device.",
                "Limit the game's frame rate, so it leaves the graphics card some time.",
            ],
            suggestion,
        );
    }
    if is("convert") {
        case.add(
            Cause::GraphicsCardBusy,
            (Certainty::Measured, weight),
            "The graphics card is too busy with the game to prepare the pictures in time.",
            evidence(None),
            &[
                "Limit the game's frame rate to the stream's, or lower its graphics settings.",
                "Close other programs that use the graphics card.",
            ],
            (case.value("frame_limiter_enable") == "off")
                .then(|| {
                    case.suggest(
                        "frame_limiter_enable",
                        "auto",
                        "Games are held near the stream's rate. Needs RivaTuner (RTSS).",
                    )
                })
                .flatten(),
        );
    }
    let captured_short = match (stream.game_fps, stream.captured_fps) {
        (Some(game), Some(captured)) => {
            let wanted = game.min(f64::from(stream.fps));
            (wanted >= 20. && captured < wanted * SHORTFALL).then_some((wanted, captured))
        }
        _ => None,
    };
    if is("capture") || captured_short.is_some() {
        case.add(
            Cause::CaptureLate,
            (
                Certainty::Measured,
                weight + captured_short.map_or(0., |(wanted, got)| (1. - got / wanted) * 100.),
            ),
            "Windows hands the pictures over late, or not all of them.",
            evidence(captured_short.map(|(wanted, captured)| {
                format!("Of {wanted} pictures a second only {captured} were captured.")
            })),
            &[
                "Run the game borderless instead of exclusive full screen.",
                "Turn off overlays and screen recorders for a test.",
            ],
            case.suggest(
                "capture",
                "auto",
                "None; it picks the fastest method for each display.",
            ),
        );
    }
    if is("packetize") || is("send") {
        case.add(
            Cause::SendingLate,
            (Certainty::Measured, weight),
            "This PC is slow to hand its packets to the network.",
            evidence(None),
            &[
                "Check this PC's network adapter: speed, driver, power saving.",
                "Look for a program that keeps the processor fully busy.",
            ],
            case.suggest("packet_pacing", "auto", "None; it is the default.")
                .or_else(|| case.lower_bitrate()),
        );
    }
}

fn game(case: &mut Case) {
    let stream = case.stream;
    // An idle desktop draws nothing new, and that is fine.
    if crate::log_redact::Redactor::public_app(&stream.game) {
        return;
    }
    let Some(game) = stream.game_fps else { return };
    let wanted = f64::from(stream.fps);
    if wanted < 24. || game >= wanted * SHORTFALL {
        return;
    }
    case.add(
        Cause::GameSlower,
        (
            if game >= 10. {
                Certainty::Likely
            } else {
                // A menu, a loading screen or a pause looks the same.
                Certainty::Possible
            },
            30. + (1. - game / wanted) * 60.,
        ),
        "The game draws fewer pictures than the stream could carry.",
        vec![format!(
            "The game drew {game} pictures a second; the stream runs at {wanted}."
        )],
        &[
            "Lower the game's graphics settings, or turn on its upscaling.",
            "Or choose a stream rate the game holds: a steady 60 looks smoother than an unsteady 120.",
            "Check that the game has no lower frame limit of its own.",
        ],
        None,
    );
}

fn bitrate(case: &mut Case) {
    let stream = case.stream;
    let pixels = f64::from(stream.width) * f64::from(stream.height) * f64::from(stream.fps);
    if pixels == 0. || stream.bitrate_kbps == 0 || stream.codec.as_deref() == Some("pyrowave") {
        return;
    }
    let bits = f64::from(stream.bitrate_kbps) * 1000. / pixels;
    let thin = if stream.codec.as_deref() == Some("h264") {
        THIN_BITS_H264
    } else {
        THIN_BITS
    };
    if bits >= thin || stream.bitrate_held_down == Some(true) {
        return;
    }
    let good = (pixels * thin * 2. / 1_000_000.).ceil();
    let cap = case.value("max_bitrate").parse::<u32>().unwrap_or(0);
    let capped = cap > 0 && stream.bitrate_kbps <= cap;
    case.add(
        Cause::ThinBitrate,
        (Certainty::Likely, 10.),
        "The bitrate is low for this picture size, so fast motion turns blocky.",
        vec![format!(
            "{} Mbps for {}x{} at {} fps; about {good:.0} Mbps look clean.",
            mbps(stream.bitrate_kbps),
            stream.width,
            stream.height,
            stream.fps
        )],
        if capped {
            &["This PC's own bitrate limit holds it down."]
        } else {
            &["Raise the bitrate in the device's streaming settings."]
        },
        capped
            .then(|| case.suggest("max_bitrate", "0", "More load on the network."))
            .flatten(),
    );
}

fn unexplained(case: &mut Case) {
    let stream = case.stream;
    let explained = case
        .findings
        .iter()
        .any(|finding| finding.cause != Cause::ThinBitrate);
    if explained {
        return;
    }
    if let (Some(slow), Some(mean)) = (stream.slow_seconds_fps, stream.sent_fps)
        && mean >= 20.
        && slow < mean * 0.8
    {
        case.add(
            Cause::UnexplainedDrops,
            (Certainty::Possible, 15.),
            "Some seconds were much slower than the rest, and no single part explains them.",
            vec![format!(
                "{mean} pictures a second on average, {slow} in the slowest twentieth of the seconds."
            )],
            &["Watch the stream live while it happens; loading screens and menus look the same afterwards."],
            None,
        );
    }
}

fn missing(stream: &Measured, enough: bool) -> Vec<&'static str> {
    let mut list = Vec::new();
    if !enough {
        list.push("the time each part of this PC took (too few pictures, or a stream from before the host kept this)");
    }
    if stream.loss_percent.is_none() {
        list.push("packet loss (this device does not report it)");
    }
    if stream.running && stream.network_queue_p95_ms.is_none() {
        list.push("waiting time in the network (only newer Nightjar versions report it)");
    }
    list.push("decoding and showing the picture on the device");
    list
}

fn device_checks(stream: &Measured, enough: bool) -> Vec<&'static str> {
    let mut list = vec![
        "Open the statistics or Stream Doctor in Nightjar on the device: it measures decoding and display, which this PC cannot see.",
        "On a TV: turn on game mode and turn off motion smoothing.",
    ];
    if stream.loss_percent.is_none() || !enough {
        list.push("Try the device on a cable once, to rule the Wi-Fi in or out.");
    }
    if stream.fps > 60 {
        list.push("Try 60 fps once: many TVs and TV boxes cannot decode or show more.");
    }
    list
}

fn mbps(kbps: u32) -> f64 {
    (f64::from(kbps) / 100.).round() / 10.
}

#[cfg(test)]
mod tests;
