//! Stream tips on the PC's side: what the host knows about an ended stream as a
//! [`advice::Record`], and the one change the owner made on a tip.
//!
//! The decisions are `rubylight_native_api::advice`'s, shared with Nightjar. The PC sees what it
//! sent and what a device reports as lost, never a decoder or a screen, so it only ever finds
//! [`advice::Kind::Loss`]: pictures lost at this bitrate. Nothing here reads a clock or a file;
//! the host's `stream_tips` keeps [`Tips`] in one file of their own.
//!
//! **Lost pictures are counted, not worked out.** [`Entry::loss_percent`] is a share of *packets*
//! over the whole stream, and error correction repairs most of them: 1 % may be a stream without
//! one lost picture, or a minute in which nothing worked. [`Record::lossy`] is the share of
//! *seconds* in which a picture was lost. One does not follow from the other, so the host counts
//! those seconds while the stream runs ([`Measured::lost_seconds`]) and `loss_percent` is not
//! converted. A device that reported nothing and never announced its reports stays unmeasured,
//! and supports no tip.
//!
//! **What is kept.** The whole [`Book`], its records included. So the session history can be lost
//! without a trace here. When the tips' file is lost, they start over after four new evenings; a
//! limit set on a tip stays in the device's settings, and the card can no longer undo it.
use crate::{
    client_warnings::version_of,
    session_history::{Entry, REASON_ENDED},
};
use rubylight_native_api::advice::{self, Book, Change, Codec, Finding, Place, Record, Setup};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The device setting a tip changes, in kbps.
pub const SETTING: &str = "max_bitrate";
/// The first Nightjar that gives stream tips itself. The console leaves its devices alone.
pub const NIGHTJAR_TIPS_SINCE: (u32, u32, u32) = (8, 0, 3);

/// Whether the app with this `User-Agent` gives tips itself. Nightjar has sent its name without a
/// version since 7.9, so a bare name may be either side of [`NIGHTJAR_TIPS_SINCE`]. It counts as
/// newer: no tip at all is better than two that disagree.
pub fn app_gives_tips(user_agent: Option<&str>) -> bool {
    user_agent
        .unwrap_or_default()
        .split_whitespace()
        .any(|token| {
            let (product, version) = token.split_once('/').unwrap_or((token, ""));
            product.eq_ignore_ascii_case("nightjar")
                && version_of(version).is_none_or(|version| version >= NIGHTJAR_TIPS_SINCE)
        })
}

/// The device's mark in the book.
pub fn peer(device: &str) -> String {
    advice::mark(&[device])
}

/// What the host knows about a stream and its history entry does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measured {
    /// The bitrate the device asked for, at most the limit in force: what the owner sees in the
    /// app and in the device's settings. The entry has the encoder's share of it.
    pub set_kbps: u32,
    /// Seconds in which the device reported a picture it could not repair. `None` when it reported
    /// nothing and never said that it would, which is not the same as no loss.
    pub lost_seconds: Option<u32>,
    /// A mark of the device's settings when the stream started.
    pub settings: String,
    /// The game has a bitrate of its own, so the device's settings do not decide it.
    pub own_settings: bool,
    /// The device was outside the local network.
    pub internet: bool,
}

/// `entry` for the book, or `None` when it cannot speak for the device's bitrate: not a normal
/// stream over Moonlight's protocol, failed, short, or run well below its bitrate for a reason
/// other than loss (the app or the host lowered it).
pub fn record(entry: &Entry, measured: &Measured) -> Option<Record> {
    let seconds = u32::try_from(entry.duration_ms / 1000).unwrap_or(u32::MAX);
    if entry.role != "stream"
        || entry.transport != "moonlight"
        || entry.end_reason != REASON_ENDED
        || entry.device.is_empty()
        // A second screen has a stream of its own at a share of the bitrate.
        || crate::state::device_uuid(&entry.device) != entry.device
        || seconds < advice::MIN_SECONDS
        || measured.set_kbps == 0
    {
        return None;
    }
    // Adaptive bitrate answers loss with a lower rate, so a lossy stream may end low.
    let lowered = u64::from(entry.bitrate_kbps) * 10 < u64::from(entry.requested_bitrate_kbps) * 8;
    if lowered && measured.lost_seconds.unwrap_or(0) == 0 {
        return None;
    }
    Some(Record {
        ended: entry.ended_unix_ms / 1000,
        seconds,
        place: Place {
            peer: peer(&entry.device),
            network: advice::mark(&[if measured.internet {
                "internet"
            } else {
                "local"
            }]),
            ..Default::default()
        },
        setup: Setup {
            codec: match entry.codec.as_str() {
                "h264" => Codec::H264,
                "hevc" => Codec::Hevc,
                "av1" => Codec::Av1,
                "pyrowave" => Codec::Pyrowave,
                _ => Codec::Unknown,
            },
            width: entry.width,
            height: entry.height,
            fps: entry.fps,
            hdr: entry.hdr,
            bitrate_kbps: measured.set_kbps,
            ..Default::default()
        },
        settings: measured.settings.clone(),
        own_settings: measured.own_settings,
        lossy: measured
            .lost_seconds
            .map(|lost| (u64::from(lost) * 1000 / u64::from(seconds)).min(1000) as u16),
        ..Default::default()
    })
}

/// The limit the owner set on a tip, while its promise is checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub device: String,
    /// When, in Unix seconds.
    pub at: u64,
    /// The limit that was set, in kbps.
    pub set_kbps: u32,
    /// The device's own limit before, exactly as it was saved; `None` when it had none.
    pub previous: Option<Value>,
    /// The owner read that it is set: the start page says it no more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
}

/// The host's book and the change it can take back.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Tips {
    pub book: Book,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied: Option<Applied>,
}

impl Tips {
    /// The tips saved in `bytes`. Damaged ones, or a book of another version, are none.
    pub fn parse(bytes: &[u8]) -> Self {
        #[derive(Deserialize)]
        struct Saved {
            book: Value,
            #[serde(default)]
            applied: Option<Applied>,
        }
        let Ok(Saved { book, applied }) = serde_json::from_slice(bytes) else {
            return Self::default();
        };
        let mut tips = Self {
            book: Book::read("", |_| serde_json::from_value(book).ok()),
            applied,
        };
        tips.settle();
        tips
    }

    /// Adds an ended stream.
    pub fn add(&mut self, record: Record, now: u64) {
        self.book.add(record, now);
        self.settle();
    }

    /// Nothing is left to take back once the change is judged or given up.
    pub fn settle(&mut self) {
        if self.book.checking().is_none() {
            self.applied = None;
        }
    }

    /// Ends the check without touching a setting: the owner changed the limit since, or the
    /// device's app gives tips itself now.
    pub fn let_go(&mut self, now: u64) {
        self.book.undo(now);
        self.applied = None;
    }
}

/// The bitrates in kbps a tip leads from and to; the PC gives no other tip.
pub fn target(finding: &Finding) -> Option<(u32, u32)> {
    match finding.change {
        Change::Bitrate { from, to } => Some((from, to)),
        _ => None,
    }
}

/// Whether most streams since the change were fine, so that "it did not help" would be wrong.
/// The clean streams of an app that did not announce its reports are unmeasured, and the check
/// judges by the others alone.
pub fn helped_after_all(finding: &Finding) -> bool {
    finding.missed && finding.now.troubled * 2 < finding.now.streams
}

/// A saved limit in kbps, whether it was saved as a number or as text.
pub fn kbps(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => number.as_u64()?.try_into().ok(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
