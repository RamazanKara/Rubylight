//! One stream's measurements as an assistant reads them and the doctor judges
//! them: the running stream's ([`Measured::live`]) and an ended one's
//! ([`Measured::ended`]) in one shape. Every field is picked by hand; a number
//! the host did not measure is absent, never zero.
use super::privacy::Names;
use crate::session_history::Entry;
use serde::Serialize;
use serde_json::Value;

/// The host's own stages, in path order, as the stutter report names them.
pub const STAGES: [&str; 5] = ["capture", "convert", "encode", "packetize", "send"];

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Measured {
    /// `live-1` or `stream-1` (the newest ended one).
    pub stream: String,
    pub device: String,
    pub game: String,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_minutes_ago: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    /// `ended`, `failed`, `start_failed` or `interrupted`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// `encoder`, `capture`, `network` or `driver`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_area: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoder: Option<String>,
    pub width: u32,
    pub height: u32,
    /// The rate the stream runs at.
    pub fps: u32,
    pub hdr: bool,
    /// The encoder's bitrate now, or when the stream ended.
    pub bitrate_kbps: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_bitrate_kbps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_kbps: Option<u32>,

    /// Pictures a second: drawn by the game or desktop, captured, and sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_fps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured_fps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_fps: Option<f64>,
    /// 5% of the seconds ran at or below this rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slow_seconds_fps: Option<f64>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub encode_p95_ms: Option<f64>,
    /// From the picture on the PC's screen to its last packet, 95% within.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_pc_p95_ms: Option<f64>,

    /// New pictures the stage times below cover.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<u64>,
    /// Pictures at least half a frame later than this stream's usual.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_pictures: Option<u64>,
    /// Time the late pictures lost, by stage, in [`STAGES`] order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_ms: Option<LostTime>,

    /// Video packets the device reported missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loss_percent: Option<f64>,
    /// Pictures the device could not rebuild from what arrived.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken_pictures: Option<u64>,
    /// How long packets waited in the network, 95% within.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_queue_p95_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_trip_ms: Option<f64>,
    /// The host lowered the bitrate because the network could not keep up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_held_down: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LostTime {
    pub capture: f64,
    pub convert: f64,
    pub encode: f64,
    pub packetize: f64,
    pub send: f64,
}

impl LostTime {
    pub fn in_order(&self) -> [f64; 5] {
        [
            self.capture,
            self.convert,
            self.encode,
            self.packetize,
            self.send,
        ]
    }

    pub fn total(&self) -> f64 {
        self.in_order().iter().sum()
    }

    /// The stage that lost the most and its share, once a millisecond was lost.
    pub fn worst(&self) -> Option<(&'static str, f64)> {
        let total = self.total();
        if total < 1. {
            return None;
        }
        let (at, lost) = self
            .in_order()
            .into_iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
        Some((STAGES[at], lost / total))
    }
}

/// A running stream as the host knows it.
pub struct Live {
    pub app_id: u32,
    /// [`crate::session::Session::info`].
    pub info: Value,
    pub requested_bitrate_kbps: u32,
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// `value` when it is above zero: the performance window reports 0 for a
/// percentile without samples.
fn measured(value: &Value) -> Option<f64> {
    number(value).filter(|number| *number > 0.).map(tenth)
}

fn tenth(value: f64) -> f64 {
    (value * 10.).round() / 10.
}

fn hundredth(value: f64) -> f64 {
    (value * 100.).round() / 100.
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn whole(value: &Value) -> u32 {
    value
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .unwrap_or(0)
}

/// The codec behind the stream's number, as the session history writes it.
fn codec(info: &Value) -> Option<String> {
    let number = info["video_format"].as_u64()?;
    Some(butterpollo_media_policy::timing_record::codec_name(u8::try_from(number).ok()?).into())
}

impl Measured {
    pub fn live(index: usize, live: &Live, names: &Names) -> Self {
        let info = &live.info;
        let performance = &info["performance"];
        let recent = &info["stutter_recent"];
        let rates = &info["pipeline_rates"];
        let rate = |key: &str| number(&rates[key]).map(|mhz| tenth(mhz / 1000.));
        let sent = info["packets_sent"].as_u64().unwrap_or(0);
        let reports = performance["fec_reports"].as_u64().unwrap_or(0);
        let missing = performance["fec_missing_packets"].as_u64().unwrap_or(0);
        let congestion = &info["congestion"];
        let link = &info["link_rate"];
        let held = matches!(link["state"].as_str(), Some("limited" | "floor"))
            || congestion["overuse_cuts"].as_u64().unwrap_or(0)
                + congestion["loss_cuts"].as_u64().unwrap_or(0)
                > 0;
        let pictures = recent["pictures"].as_u64().filter(|pictures| *pictures > 0);
        Self {
            stream: format!("live-{}", index + 1),
            device: names
                .device(info["uuid"].as_str().unwrap_or_default())
                .into(),
            game: names.app(live.app_id).into(),
            running: true,
            duration_seconds: number(&info["uptime_seconds"]).map(|seconds| seconds as u64),
            codec: codec(info),
            encoder: text(&info["encoder"]),
            width: whole(&info["width"]),
            height: whole(&info["height"]),
            fps: whole(&info["fps"]),
            hdr: info["hdr"].as_bool().unwrap_or(false),
            bitrate_kbps: whole(&info["encoder_bitrate_kbps"]),
            requested_bitrate_kbps: (live.requested_bitrate_kbps > 0)
                .then_some(live.requested_bitrate_kbps),
            sent_kbps: number(&performance["bitrate_mbps"])
                .filter(|mbps| *mbps > 0.)
                .map(|mbps| (mbps * 1000.) as u32),
            game_fps: rate("source_mhz"),
            captured_fps: rate("capture_mhz"),
            sent_fps: rate("output_mhz").or_else(|| measured(&performance["fps"])),
            encode_p95_ms: measured(&performance["encode_p95_ms"]),
            on_pc_p95_ms: measured(&performance["present_to_send_p95_ms"]),
            pictures,
            late_pictures: pictures.and(recent["late_pictures"].as_u64()),
            lost_ms: pictures.map(|_| lost(&recent["stages"])),
            loss_percent: (reports > 0 && sent > 0)
                .then(|| hundredth(missing as f64 * 100. / sent as f64)),
            broken_pictures: (reports > 0)
                .then(|| performance["fec_unrecoverable_frames"].as_u64())
                .flatten(),
            network_queue_p95_ms: number(&congestion["queue_p95_ms"])
                .filter(|_| congestion["fresh"].as_bool() == Some(true))
                .map(tenth),
            round_trip_ms: measured(&link["rtt_ms"]),
            bitrate_held_down: Some(held),
            warnings: info["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|warning| text(&warning["message"]))
                .collect(),
            ..Self::default()
        }
    }

    pub fn ended(index: usize, entry: &Entry, names: &Names, now_unix_ms: u64) -> Self {
        let started = entry.fps > 0;
        let some = |value: f64| (value > 0.).then(|| tenth(value));
        let timing = entry.timing.as_ref();
        Self {
            stream: format!("stream-{}", index + 1),
            device: names.device(&entry.device).into(),
            game: names.app(entry.app_id).into(),
            ended_minutes_ago: Some(now_unix_ms.saturating_sub(entry.ended_unix_ms) / 60_000),
            duration_seconds: (entry.duration_ms > 0).then_some(entry.duration_ms / 1000),
            end: Some(entry.end_reason.clone()),
            failure: Some(entry.end_detail.clone()).filter(|detail| !detail.is_empty()),
            failure_area: entry.end_category.clone(),
            codec: Some(entry.codec.clone()).filter(|codec| !codec.is_empty()),
            encoder: timing
                .map(|timing| timing.encoder.clone())
                .filter(|encoder| !encoder.is_empty()),
            width: entry.width,
            height: entry.height,
            fps: entry.fps,
            hdr: entry.hdr,
            bitrate_kbps: entry.bitrate_kbps,
            requested_bitrate_kbps: (entry.requested_bitrate_kbps > 0)
                .then_some(entry.requested_bitrate_kbps),
            sent_kbps: (entry.mean_bitrate_kbps > 0.).then_some(entry.mean_bitrate_kbps as u32),
            game_fps: timing.and_then(|timing| some(timing.game_fps)),
            captured_fps: timing.and_then(|timing| some(timing.captured_fps)),
            sent_fps: started.then(|| some(entry.mean_fps)).flatten(),
            slow_seconds_fps: some(entry.p95_fps),
            encode_p95_ms: timing.and_then(|timing| some(timing.encode_p95_ms)),
            pictures: timing.map(|timing| timing.pictures),
            late_pictures: timing.map(|timing| timing.late_pictures),
            lost_ms: timing.map(|timing| LostTime {
                capture: timing.lost_capture_ms,
                convert: timing.lost_convert_ms,
                encode: timing.lost_encode_ms,
                packetize: timing.lost_packetize_ms,
                send: timing.lost_send_ms,
            }),
            loss_percent: entry.loss_percent,
            bitrate_held_down: timing.map(|timing| timing.bitrate_held_down),
            ..Self::default()
        }
    }

    /// Late pictures as a share of the measured ones.
    pub fn late_percent(&self) -> Option<f64> {
        let pictures = self.pictures.filter(|pictures| *pictures > 0)?;
        Some(hundredth(
            self.late_pictures? as f64 * 100. / pictures as f64,
        ))
    }

    /// One picture's time at the stream's rate.
    pub fn frame_ms(&self) -> Option<f64> {
        (self.fps > 0).then(|| 1000. / f64::from(self.fps))
    }
}

/// The stutter report's stage list as [`LostTime`].
fn lost(stages: &Value) -> LostTime {
    let mut lost = LostTime::default();
    for stage in stages.as_array().into_iter().flatten() {
        let ms = number(&stage["lost_ms"]).unwrap_or(0.);
        match stage["id"].as_str() {
            Some("capture") => lost.capture = ms,
            Some("convert") => lost.convert = ms,
            Some("encode") => lost.encode = ms,
            Some("packetize") => lost.packetize = ms,
            Some("send") => lost.send = ms,
            _ => {}
        }
    }
    lost
}
