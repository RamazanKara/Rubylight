//! The graphics card check a person starts in the console: which streams it tries, what it
//! measures of each, and the report they read before they pass it on. The report holds only what
//! [`Report`] has a field for; free text among it (a driver's error, a warning) the host still
//! passes through its privacy filter, and nothing is ever sent by itself.

use crate::codec_support::Codec;
use serde::{Deserialize, Serialize};
use std::{fmt::Write, time::Duration};

/// Pictures of one try: two seconds at 60 a second.
pub const PICTURES: usize = 120;
/// From this picture on the bitrate is half.
pub const HALF_RATE_AT: usize = 60;
/// This picture is asked to be a keyframe, as after a loss that nothing else repairs.
pub const KEYFRAME_AT: usize = 30;
/// From this picture on the one before it is reported lost, until the encoder repairs that.
pub const LOSS_AT: usize = 95;
/// Pictures left out of each half's rate, so that the encoder settles first.
const SETTLE: usize = 15;
/// The longest free text the report takes over.
const MAX_TEXT: usize = 300;

/// One stream to try.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// 0 H.264, 1 HEVC, 2 AV1.
    pub codec: u8,
    pub hdr: bool,
    pub yuv444: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl Case {
    fn new(codec: Codec, (width, height): (u32, u32), bitrate_kbps: u32) -> Self {
        Self {
            codec: codec.id,
            hdr: codec.hdr,
            yuv444: codec.yuv444,
            width,
            height,
            fps: 60,
            bitrate_kbps,
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{} {}x{} at {} fps",
            Codec::new(self.codec, self.hdr, self.yuv444).label(),
            self.width,
            self.height,
            self.fps
        )
    }
}

/// The streams to try for the codecs the startup probe found (`SCM_*` bits). A codec it did not
/// find is not asked for again.
pub fn cases(flags: u32) -> Vec<Case> {
    let found = |codec: &Codec| flags & codec.bit() != 0;
    let normal = Codec::ALL.into_iter().filter(found);
    let full_colour = Codec::NATIVE_444.into_iter().filter(found);
    normal
        .flat_map(|codec| {
            [
                Case::new(codec, (1920, 1080), 20_000),
                Case::new(codec, (3840, 2160), 60_000),
            ]
        })
        .chain(full_colour.map(|codec| Case::new(codec, (1920, 1080), 30_000)))
        .collect()
}

/// What one try measured. Times are in microseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    pub backend: String,
    pub adapter: String,
    /// Opening the encoder, and its first picture after that.
    pub opened_us: u64,
    pub first_us: u64,
    /// Handed to the encoder, given back by it, and left out because it was still busy.
    pub sent: usize,
    pub returned: usize,
    pub skipped: usize,
    /// From handing a picture over to its last byte, without the first one.
    pub times_us: Vec<u32>,
    /// Bytes of each picture that came back, in order.
    pub sizes: Vec<u32>,
    /// Whether the picture asked for as a keyframe was one.
    pub keyframe: Option<bool>,
    /// Whether a lost picture was repaired without a keyframe; `None` where the encoder
    /// offers no such repair.
    pub repaired: Option<bool>,
    /// The colours are converted beside the game's queue, as intended.
    pub compute: bool,
    /// The parts a picture is sent in before it is complete; 0 when it is sent whole.
    pub slices: u8,
    pub warnings: Vec<String>,
}

impl Measured {
    fn percentile(&self, percent: usize) -> Option<Duration> {
        let mut times = self.times_us.clone();
        times.sort_unstable();
        let last = times.len().checked_sub(1)?;
        Some(Duration::from_micros(times[last * percent / 100].into()))
    }

    /// The rate in kbit/s before and after the bitrate was halved.
    pub fn rates(&self, fps: u32) -> Option<(u64, u64)> {
        let rate = |sizes: &[u32]| {
            let bytes: u64 = sizes.iter().map(|size| u64::from(*size)).sum();
            bytes * 8 * u64::from(fps) / 1000 / sizes.len().max(1) as u64
        };
        Some((
            rate(self.sizes.get(KEYFRAME_AT + SETTLE..HALF_RATE_AT)?),
            rate(self.sizes.get(HALF_RATE_AT + SETTLE..LOSS_AT)?),
        ))
    }

    /// The encoder gave every picture back.
    pub fn complete(&self) -> bool {
        self.returned == self.sent && self.sent > 0
    }
}

/// How one try ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Measured(Box<Measured>),
    /// The driver refused it and still works.
    Refused(String),
    /// The driver failed in a way after which it is left alone: the helper ended, hung or
    /// lost the graphics card.
    Broke(String),
    /// No answer in time. A busy PC does that as well as a driver that hangs, so it says nothing
    /// about the driver.
    Unfinished,
}

impl Outcome {
    /// Whether the next stream may be tried.
    pub fn goes_on(&self) -> bool {
        match self {
            Self::Measured(measured) => measured.complete(),
            Self::Refused(_) => true,
            Self::Broke(_) | Self::Unfinished => false,
        }
    }

    /// Why no further stream is tried after this one.
    pub fn why_it_ends(&self) -> &'static str {
        match self {
            Self::Unfinished => "The check could not finish. Try again when the PC has less to do.",
            _ => "The graphics driver failed, so it was left alone.",
        }
    }
}

/// Everything the report may hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub version: String,
    pub windows: Option<String>,
    pub cards: Vec<String>,
    /// The first card's driver.
    pub driver: Option<String>,
    /// Whether Windows schedules on the graphics card itself.
    pub scheduling: Option<bool>,
    /// Encoder settings that differ from their default.
    pub settings: Vec<(String, String)>,
    /// Codecs the startup probe did not find.
    pub missing: Vec<&'static str>,
    pub tries: Vec<(Case, Outcome)>,
    /// Streams that were not tried any more.
    pub left_out: usize,
    /// Why, in one sentence.
    pub ended_early: Option<String>,
}

/// The settings whose values the report names.
pub fn reported_setting(key: &str) -> bool {
    matches!(
        key,
        "encoder" | "hevc_mode" | "av1_mode" | "stream_preset" | "capture"
    ) || key.starts_with("nvenc_")
        || key.starts_with("amd_")
}

/// `value` when it is a number, a switch or a choice; what somebody typed is not shown.
fn plain_setting(value: &str) -> &str {
    let plain = (1..=24).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if plain { value } else { "(own text)" }
}

/// NVIDIA's own number for a driver: Windows says `32.0.16.2124`, NVIDIA 621.24.
fn nvidia_number(driver: &str) -> Option<String> {
    let mut parts = driver.rsplit('.');
    let last: u32 = parts.next()?.parse().ok()?;
    let before: u32 = parts.next()?.parse().ok()?;
    let number = before % 10 * 10_000 + last;
    (last < 10_000 && number >= 10_000).then(|| format!("{}.{:02}", number / 100, number % 100))
}

/// `text` with at most `limit` characters, cut between two words: half a name or address is one
/// no filter knows any more.
pub fn shortened(text: &str, limit: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(limit) else {
        return text.to_owned();
    };
    let whole = text[..end].rfind(char::is_whitespace).unwrap_or(0);
    format!("{}...", text[..whole].trim_end())
}

/// What turns free text into what may be shown.
type Clean<'a> = &'a dyn Fn(&str) -> String;

/// Every value of the report comes through here: on one line, filtered, and only then cut.
fn one_line(text: &str, clean: Clean) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    shortened(&clean(&text), MAX_TEXT)
}

fn ms(time: Duration) -> String {
    format!("{:.1} ms", time.as_secs_f64() * 1000.0)
}

fn yes(answer: Option<bool>) -> &'static str {
    match answer {
        Some(true) => "yes",
        Some(false) => "no",
        None => "not offered",
    }
}

impl Report {
    /// The report as its reader sees it, and as it is saved or copied: there is no other form.
    /// `clean` takes out of each value what names a person, a device or an address.
    pub fn text(&self, clean: Clean) -> String {
        let mut out = String::from("Rubylight graphics card check\n");
        let mut line = |name: &str, value: &str| {
            let _ = writeln!(out, "{name}: {}", one_line(value, clean));
        };
        line("Rubylight", &self.version);
        line("Windows", self.windows.as_deref().unwrap_or("unknown"));
        for card in &self.cards {
            line("Graphics card", card);
        }
        if let Some(driver) = &self.driver {
            let nvidia = self.cards.first().is_some_and(|c| c.contains("NVIDIA"));
            match nvidia_number(driver).filter(|_| nvidia) {
                Some(number) => line("Driver", &format!("{number} ({driver})")),
                None => line("Driver", driver),
            }
        }
        let scheduling = match self.scheduling {
            Some(true) => "on",
            Some(false) => "off",
            None => "unknown",
        };
        line("Hardware-accelerated GPU scheduling", scheduling);
        for (key, value) in &self.settings {
            line(
                "Changed setting",
                &format!("{key} = {}", plain_setting(value)),
            );
        }
        if !self.missing.is_empty() {
            line("Not offered on this PC", &self.missing.join(", "));
        }
        for (case, outcome) in &self.tries {
            let _ = writeln!(out, "\n{}", case.label());
            match outcome {
                Outcome::Measured(measured) => measured.write(case, clean, &mut out),
                Outcome::Refused(error) => {
                    let _ = writeln!(out, "  Refused: {}", one_line(error, clean));
                }
                Outcome::Broke(error) => {
                    let _ = writeln!(out, "  FAILED: {}", one_line(error, clean));
                }
                Outcome::Unfinished => {
                    let _ = writeln!(out, "  No answer in time. The PC may have been busy.");
                }
            }
        }
        if let Some(reason) = &self.ended_early {
            let _ = writeln!(
                out,
                "\nEnded early, {} not tried: {}",
                self.left_out,
                one_line(reason, clean)
            );
        }
        out.push_str(
            "\nMade-up pictures, no game and no network. Times run from handing a picture to the encoder until it is complete.\n",
        );
        out
    }
}

impl Measured {
    fn write(&self, case: &Case, clean: Clean, out: &mut String) {
        let mut line = |text: String| {
            let _ = writeln!(out, "  {}", one_line(&text, clean));
        };
        line(format!("Encoder: {} on {}", self.backend, self.adapter));
        line(format!(
            "Ready after {}, first picture {}",
            ms(Duration::from_micros(self.opened_us)),
            ms(Duration::from_micros(self.first_us))
        ));
        line(format!(
            "Pictures: {} of {} came back{}",
            self.returned,
            self.sent,
            match self.skipped {
                0 => String::new(),
                skipped => format!(", {skipped} left out because the encoder was busy"),
            }
        ));
        if let (Some(middle), Some(high), Some(worst)) = (
            self.percentile(50),
            self.percentile(95),
            self.percentile(100),
        ) {
            line(format!(
                "Time per picture: {} usually, {} for 95 of 100, {} at worst",
                ms(middle),
                ms(high),
                ms(worst)
            ));
        }
        if let Some((full, half)) = self.rates(case.fps) {
            line(format!(
                "Bitrate: {full} kbit/s of {}, then {half} of {}",
                case.bitrate_kbps,
                case.bitrate_kbps / 2
            ));
        }
        line(format!(
            "Keyframe when asked: {}; loss repaired without one: {}",
            yes(self.keyframe),
            yes(self.repaired)
        ));
        line(format!(
            "Colours converted beside the game: {}; sent in parts: {}",
            yes(Some(self.compute)),
            match self.slices {
                0 | 1 => "no".to_owned(),
                parts => parts.to_string(),
            }
        ));
        for warning in &self.warnings {
            line(format!("Warning: {warning}"));
        }
    }
}

#[cfg(test)]
mod tests;
