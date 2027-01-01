//! What arrived, what is still missing and which input was applied. Both sides send it: Nightjar
//! about pictures and sound, the PC about input, microphone and uploads.
//!
//! The arrival times keep the layout of [`crate::transport_feedback`] (a stride, 4 µs steps, at
//! most 480 entries) and count our datagrams' 64-bit sequence. All else is a state: it stands in
//! every report until it is over, and counters run on, so a lost report costs nothing.
//!
//! After the part's head (flag [`SKIPPED`]: this report doesn't start where the last one ended):
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u64 | sequence of entry 0 |
//! | 8 | u32 | report, from 0 |
//! | 12 | u32 | arrival of entry offset 0: the sender's monotonic clock in µs, its low 32 bits |
//! | 16 | u16 | entries, at most [`MAX_ENTRIES`]; 0 when nothing arrived |
//! | 18 | u16 | stride, 1 to [`MAX_STRIDE`]: entry `i` is sequence `base + i × stride` |
//! | 20 | u16 | datagrams that came after the report that covered them |
//! | 22 | u16 | input round ([`super::input`]); 0 from Nightjar |
//! | 24 | u32 | the newest input datagram applied completely |
//! | 28 | u8 | ranges, at most [`MAX_MISSING`] |
//! | 29 | u8 | tracks, at most [`MAX_TRACKS`] |
//! | 30 | u16 × entries | arrival in 4 µs steps, [`NOT_RECEIVED`] for none |
//! | | 9 × ranges | [`Missing`]: track u16, picture u32, block u8, first shard u8, shards u8 |
//! | | 22 × tracks | [`TrackState`]: track u16, epoch u16, need u8, reserved u8, have u32, shards u32, lost u32, unrepaired u32 |
//!
//! A report leaves every 50 ms, one that names a new gap at once. What doesn't fit one datagram
//! goes into the next.

use alloc::vec::Vec;

use super::Fields;
use super::picture::MAX_BLOCKS;
pub use crate::transport_feedback::{
    INTERVAL_US, MAX_ENTRIES, MAX_OFFSET, MAX_STRIDE, NOT_RECEIVED, TICK_US,
};

/// Part flag: sequences were skipped before this report.
pub const SKIPPED: u8 = 1;
/// Ranges of missing shards in one report.
pub const MAX_MISSING: usize = 32;
/// Tracks in one report.
pub const MAX_TRACKS: usize = 16;

const FIXED_BYTES: usize = 30;
const MISSING_BYTES: usize = 9;
const TRACK_BYTES: usize = 22;

/// Shards of one block, below [`MAX_SHARDS`](super::picture::MAX_SHARDS), that didn't come and that parity didn't bring back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    pub track: u16,
    pub picture: u32,
    pub block: u8,
    pub first: u8,
    pub shards: u8,
}

/// What a track waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Need {
    #[default]
    Nothing = 0,
    Keyframe = 1,
    /// A keyframe, or any picture that needs none after [`TrackState::have`].
    After = 2,
}

/// How one track does. The counters run over the epoch and wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackState {
    pub track: u16,
    pub epoch: u16,
    pub need: Need,
    /// The newest picture that was decoded.
    pub have: u32,
    /// Shards of the blocks that are done with, those among them that didn't come at first, and
    /// those that neither parity nor a resend brought back.
    pub shards: u32,
    pub lost: u32,
    pub unrepaired: u32,
}

/// One report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feedback {
    pub base: u64,
    pub report: u32,
    pub base_arrival_us: u32,
    pub stride: u16,
    pub late: u16,
    pub input_round: u16,
    pub input_applied: u32,
    /// Offsets in [`TICK_US`] steps, or [`NOT_RECEIVED`].
    pub entries: Vec<u16>,
    pub missing: Vec<Missing>,
    pub tracks: Vec<TrackState>,
}

impl Feedback {
    /// Bytes [`Self::encode_into`] appends.
    pub fn encoded_len(&self) -> usize {
        FIXED_BYTES
            + 2 * self.entries.len()
            + MISSING_BYTES * self.missing.len()
            + TRACK_BYTES * self.tracks.len()
    }

    /// Appends the bytes after the part's head; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if !self.valid() {
            return false;
        }
        out.reserve(self.encoded_len());
        out.extend_from_slice(&self.base.to_le_bytes());
        out.extend_from_slice(&self.report.to_le_bytes());
        out.extend_from_slice(&self.base_arrival_us.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.stride.to_le_bytes());
        out.extend_from_slice(&self.late.to_le_bytes());
        out.extend_from_slice(&self.input_round.to_le_bytes());
        out.extend_from_slice(&self.input_applied.to_le_bytes());
        out.extend_from_slice(&[self.missing.len() as u8, self.tracks.len() as u8]);
        for entry in &self.entries {
            out.extend_from_slice(&entry.to_le_bytes());
        }
        for missing in &self.missing {
            out.extend_from_slice(&missing.track.to_le_bytes());
            out.extend_from_slice(&missing.picture.to_le_bytes());
            out.push(missing.block);
            out.extend_from_slice(&missing.first.to_le_bytes());
            out.extend_from_slice(&missing.shards.to_le_bytes());
        }
        for track in &self.tracks {
            out.extend_from_slice(&track.track.to_le_bytes());
            out.extend_from_slice(&track.epoch.to_le_bytes());
            out.extend_from_slice(&[track.need as u8, 0]);
            for count in [track.have, track.shards, track.lost, track.unrepaired] {
                out.extend_from_slice(&count.to_le_bytes());
            }
        }
        true
    }

    /// `None` past a limit or with fewer bytes than the counts need, before anything is stored.
    pub fn decode(body: &[u8]) -> Option<Self> {
        let mut f = Fields(body);
        let (base, report, base_arrival_us) = (f.u64()?, f.u32()?, f.u32()?);
        let (entries, stride) = (usize::from(f.u16()?), f.u16()?);
        let (late, input_round, input_applied) = (f.u16()?, f.u16()?, f.u32()?);
        let (missing, tracks) = (usize::from(f.u8()?), usize::from(f.u8()?));
        if entries > MAX_ENTRIES || missing > MAX_MISSING || tracks > MAX_TRACKS {
            return None;
        }
        let entries = f.bytes(2 * entries)?;
        let missing = f.bytes(MISSING_BYTES * missing)?;
        let tracks = f.bytes(TRACK_BYTES * tracks)?;
        let feedback = Self {
            base,
            report,
            base_arrival_us,
            stride,
            late,
            input_round,
            input_applied,
            entries: entries
                .as_chunks()
                .0
                .iter()
                .map(|entry| u16::from_le_bytes(*entry))
                .collect(),
            missing: missing
                .as_chunks::<MISSING_BYTES>()
                .0
                .iter()
                .map(|range| {
                    let mut f = Fields(range);
                    Some(Missing {
                        track: f.u16()?,
                        picture: f.u32()?,
                        block: f.u8()?,
                        first: f.u8()?,
                        shards: f.u8()?,
                    })
                })
                .collect::<Option<_>>()?,
            tracks: tracks
                .as_chunks::<TRACK_BYTES>()
                .0
                .iter()
                .map(|track| {
                    let mut f = Fields(track);
                    let (track, epoch, need) = (f.u16()?, f.u16()?, f.u8()?);
                    f.u8()?;
                    Some(TrackState {
                        track,
                        epoch,
                        // One this version doesn't know is met by a keyframe as well.
                        need: match need {
                            0 => Need::Nothing,
                            2 => Need::After,
                            _ => Need::Keyframe,
                        },
                        have: f.u32()?,
                        shards: f.u32()?,
                        lost: f.u32()?,
                        unrepaired: f.u32()?,
                    })
                })
                .collect::<Option<_>>()?,
        };
        feedback.valid().then_some(feedback)
    }

    /// Each entry as `(sequence, µs after the base arrival)`, `None` for one that didn't arrive.
    pub fn packets(&self) -> impl Iterator<Item = (u64, Option<u64>)> + '_ {
        let sequence = |i: usize| self.base + i as u64 * u64::from(self.stride);
        self.entries.iter().enumerate().map(move |(i, &entry)| {
            let offset = (entry != NOT_RECEIVED).then(|| u64::from(entry) * TICK_US);
            (sequence(i), offset)
        })
    }

    fn valid(&self) -> bool {
        self.entries.len() <= MAX_ENTRIES
            && (1..=MAX_STRIDE).contains(&self.stride)
            && self.missing.len() <= MAX_MISSING
            && self.tracks.len() <= MAX_TRACKS
            && self
                .base
                .checked_add(MAX_ENTRIES as u64 * u64::from(MAX_STRIDE))
                .is_some()
            && self.missing.iter().all(|range| {
                range.shards != 0
                    && range.first.checked_add(range.shards).is_some()
                    && range.block < MAX_BLOCKS
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::datagram::{FIRST_DATAGRAM, MIN_DATAGRAM};
    use super::super::picture::MAX_SHARDS;
    use super::*;
    use alloc::vec;

    fn full() -> Feedback {
        Feedback {
            stride: 1,
            entries: vec![1; MAX_ENTRIES],
            ..Default::default()
        }
    }

    #[test]
    fn a_full_report_leaves_room_for_four_tracks_and_gaps() {
        let report = Feedback {
            tracks: vec![TrackState::default(); 4],
            missing: vec![
                Missing {
                    shards: 1,
                    ..Default::default()
                };
                7
            ],
            ..full()
        };
        assert!(MIN_DATAGRAM + report.encoded_len() <= FIRST_DATAGRAM);
    }

    #[test]
    fn a_report_past_a_limit_is_refused() {
        let mut bytes = Vec::new();
        assert!(full().encode_into(&mut bytes));
        assert_eq!(bytes.len(), full().encoded_len());
        assert!(Feedback::decode(&bytes).is_some());
        assert!(Feedback::decode(&bytes[..bytes.len() - 1]).is_none());
        for (at, value) in [(16, 481), (18, 0), (18, 65), (28, 33), (28, 17 << 8)] {
            let mut bad = bytes.clone();
            bad[at..at + 2].copy_from_slice(&u16::to_le_bytes(value));
            bad.resize(4000, 0);
            assert!(Feedback::decode(&bad).is_none(), "{at} {value}");
        }
        let ends_late = Missing {
            first: MAX_SHARDS - 1,
            shards: 2,
            ..Default::default()
        };
        let no_block = Missing {
            block: MAX_BLOCKS,
            shards: 1,
            ..Default::default()
        };
        for bad in [
            Feedback {
                missing: vec![no_block],
                ..full()
            },
            Feedback {
                stride: 0,
                ..full()
            },
            Feedback {
                base: u64::MAX,
                ..full()
            },
            Feedback {
                missing: vec![Missing::default()],
                ..full()
            },
            Feedback {
                missing: vec![ends_late],
                ..full()
            },
            Feedback {
                entries: vec![0; MAX_ENTRIES + 1],
                ..full()
            },
        ] {
            assert!(!bad.encode_into(&mut Vec::new()));
        }
    }

    #[test]
    fn entries_name_their_sequences() {
        let report = Feedback {
            base: 1 << 40,
            stride: 3,
            entries: vec![0, NOT_RECEIVED, 5],
            ..Default::default()
        };
        let packets: Vec<_> = report.packets().collect();
        let base = 1 << 40;
        assert_eq!(
            packets,
            [(base, Some(0)), (base + 3, None), (base + 6, Some(20))]
        );
    }
}
