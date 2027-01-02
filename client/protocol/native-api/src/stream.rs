//! Play over the native connection. These are JSON bodies, never HTTPS routes.
//! LAUNCH, RESUME and PLAN return an [Answer] or a [Refusal]. RESUME and END
//! take just the old [Attachment]. END releases this stream, leaving the game
//! running, and returns {}. All changes carry an operation in the request head.
//! Track lifecycle, pause and immediate stop use native::record::Urgent.
use crate::session::GameTarget;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{fmt, marker::PhantomData};

/// Check before decoding. No stream request carries a raw body.
pub const MAX_REQUEST: usize = 16 << 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub app_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_uuid: Option<String>,
    /// Resume the running game without naming a `GameTarget`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume: bool,
    /// A deliberate join of this generation. An automatic return uses RESUME.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<GameTarget>,
    pub plan: Plan,
    #[serde(default, skip_serializing_if = "Options::empty")]
    pub options: Options,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub host_audio: bool,
    pub pause_and_play: Option<String>,
    pub confirm_replace: Option<bool>,
    /// Pre-attach before starting games that enumerate controllers only once.
    pub controllers: Option<String>,
    pub clipboard_sync: bool,
    pub launch_curtain: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub launch_curtain_progress: bool,
    pub motion_cover: bool,
    pub session_switch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub access_notice: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running_game: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guests_changed: bool,
    pub rate_change: Option<bool>,
    pub wireless: bool,
    /// Granted socket buffers, pictures first, everything else second.
    pub receive_kib: [u32; 2],
}

impl Options {
    fn empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Never reserve from an untrusted count or decode an extra entry.
fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct List<T, const N: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> de::Visitor<'de> for List<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {N} entries")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut list = Vec::new();
            while list.len() < N {
                let Some(entry) = seq.next_element()? else {
                    return Ok(list);
                };
                list.push(entry);
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(N + 1, &self));
            }
            Ok(list)
        }
    }
    d.deserialize_seq(List::<T, N>(PhantomData))
}

/// Whole desired set. Entry ids come from the client and are stable across revisions.
/// A plan either succeeds in full or leaves the holding plan untouched.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Zero at launch. For PLAN, the revision last seen in the answer.
    pub revision: u64,
    #[serde(deserialize_with = "bounded::<_, _, 8>")]
    pub pictures: Vec<Picture>,
    #[serde(deserialize_with = "bounded::<_, _, 16>")]
    pub sounds: Vec<Sound>,
    #[serde(default)]
    pub microphone: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Picture {
    pub id: u8,
    pub source: PictureSource,
    pub width: u16,
    pub height: u16,
    pub rate_millihz: u32,
    pub bitrate_kbps: u32,
    /// native::picture::codec, **one based**, as offered in ClientHello.
    pub codec: u8,
    pub bits: u8,
    /// native::picture::chroma.
    pub chroma: u8,
    /// One hdr format bit, zero for SDR.
    pub hdr: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fec_percent: Option<u8>,
    #[serde(default)]
    pub vrr: bool,
    #[serde(default)]
    pub full_range: bool,
    /// Client asks for reference-frame invalidation; host answers whether it is active.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invalidation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PictureSource {
    Display {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        monitor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<Display>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale_percent: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render_scale_percent: Option<u16>,
    },
    #[serde(other)]
    Unknown,
}

impl Default for PictureSource {
    fn default() -> Self {
        Self::Display {
            monitor: None,
            display: None,
            scale_percent: None,
            render_scale_percent: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SoundSource {
    #[default]
    Mix,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Display {
    Physical,
    Extended,
    Exclusive,
    ExtendedPrimary,
    ExtendedPrimaryIsolated,
    ExtendedIsolated,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub id: u8,
    pub source: SoundSource,
    /// One audio_ext::CODEC_* bit. Packets never contain RTP or chunk headers.
    pub codec: u8,
    pub channels: u8,
    pub packet_ms: u8,
    #[serde(default)]
    pub high_quality: bool,
    /// Both zero except for hi-res PCM.
    #[serde(default)]
    pub pcm_rate_hz: u32,
    #[serde(default)]
    pub pcm_bits: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    /// The PC's HostHello.run.
    pub run: [u8; 16],
    pub session: u64,
    /// Also the id of an urgent Stop with target::ATTACHMENT.
    pub id: u32,
    pub owner_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub attachment: Attachment,
    pub plan: Plan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: u16,
    pub epoch: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureTrack {
    pub entry: u8,
    pub track: Track,
    pub surface: u16,
    pub transform: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundTrack {
    pub entry: u8,
    pub track: Track,
    /// The sound revision in TrackReady and every sound datagram.
    pub format: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tracks {
    #[serde(deserialize_with = "bounded::<_, _, 8>")]
    pub pictures: Vec<PictureTrack>,
    #[serde(deserialize_with = "bounded::<_, _, 16>")]
    pub sounds: Vec<SoundTrack>,
    pub microphone: Option<Track>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub attachment: Attachment,
    /// The effective settings, with their new revision.
    pub plan: Plan,
    pub tracks: Tracks,
    pub game: Option<GameTarget>,
    pub desktop: bool,
    /// This co-op slot owns gamepads and cannot drive the desktop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub controllers_only: bool,
    #[serde(default, deserialize_with = "bounded::<_, _, 16>")]
    pub warnings: Vec<Warning>,
}

// Same UTF-8 byte limits as the shared launch warning sent by the host.
fn warning_text<'de, D: Deserializer<'de>, const N: usize>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    if text.len() > N {
        return Err(de::Error::custom("launch warning too long"));
    }
    Ok(text)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    #[serde(deserialize_with = "warning_text::<_, 64>")]
    pub code: String,
    #[serde(deserialize_with = "warning_text::<_, 512>")]
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: Reason,
    pub message: String,
    /// PLAN can refuse a change and report the plan still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holding: Option<Box<Answer>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Invalid,
    Unpaired,
    Forbidden,
    ApplicationNotFound,
    Guest,
    Conflict,
    ConfirmReplacement,
    Unavailable,
    NoEncoder,
    OtherAccount,
    UnsupportedSource,
    EncoderLimit,
    DecoderLimit,
    DisplayBusy,
    WouldInterrupt,
    Stale,
    Moved,
    #[serde(other)]
    Unknown,
}
