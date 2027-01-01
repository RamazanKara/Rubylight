//! One negotiated sound track. Four packet slots (16 KiB logical payload).
//! Deliver immediately in order. Only a gap can make a packet wait, for at most
//! two later packets or 10 ms. Bound concealment even after a long silence.

use super::pieces::Pieces;
use nightjar_engine::audio::AudioStats;
use rubylight_native::wire::{
    datagram::{MAX_SOUND_PACKET, MAX_SOUND_PIECES, PartHead, Sound, kind},
    feedback::TrackState,
};

#[derive(Default)]
struct Slot {
    position: Option<u32>,
    captured: Option<u32>,
    since: u64,
    packet: Pieces,
}

pub struct Audio {
    pub state: TrackState,
    pub stats: AudioStats,
    pub last_capture: Option<u32>,
    format: u8,
    samples: u32,
    next: u32,
    slots: [Slot; 4],
}

impl Audio {
    pub fn new(track: u16, epoch: u16, format: u8, samples: u32) -> Self {
        Self {
            state: TrackState {
                track,
                epoch,
                ..Default::default()
            },
            stats: AudioStats::default(),
            last_capture: None,
            format,
            samples,
            next: 0,
            slots: Default::default(),
        }
    }

    pub fn push(
        &mut self,
        head: PartHead,
        sound: Sound<'_>,
        now: u64,
        mut play: impl FnMut(Option<&[u8]>),
    ) {
        if head.kind != kind::SOUND
            || head.track != self.state.track
            || head.epoch != self.state.epoch
            || sound.format != self.format
            || self.samples == 0
            || sound.pieces > MAX_SOUND_PIECES
        {
            return;
        }
        for copy in sound.copies.iter().flatten().rev() {
            let position = sound.position.wrapping_sub(u32::from(copy.back));
            if self.put(
                Sound {
                    position,
                    captured_us: None,
                    packet: copy.packet,
                    piece: 0,
                    pieces: 1,
                    copies: [None; 2],
                    ..sound
                },
                now,
            ) {
                self.stats.packet_count_fec_recovered =
                    self.stats.packet_count_fec_recovered.wrapping_add(1);
            }
        }
        if self.put(sound, now) {
            self.stats.packet_count_audio = self.stats.packet_count_audio.wrapping_add(1);
        }
        self.flush(now, &mut play);
    }

    fn put(&mut self, sound: Sound<'_>, now: u64) -> bool {
        let distance = sound.position.wrapping_sub(self.next);
        if distance >= 1 << 31 || !distance.is_multiple_of(self.samples) {
            return false;
        }
        if distance / self.samples >= self.slots.len() as u32 {
            self.next = sound.position;
            for slot in &mut self.slots {
                slot.position = None;
            }
        }
        let at = self
            .slots
            .iter()
            .position(|s| s.position == Some(sound.position))
            .or_else(|| self.slots.iter().position(|s| s.position.is_none()));
        let Some(slot) = at.map(|i| &mut self.slots[i]) else {
            return false;
        };
        if slot.position.is_none() {
            slot.position = Some(sound.position);
            slot.since = now;
            slot.captured = sound.captured_us;
            slot.packet.reset(sound.pieces);
        }
        slot.captured == sound.captured_us
            && slot
                .packet
                .add(sound.piece, sound.pieces, sound.packet, MAX_SOUND_PACKET)
    }

    pub(crate) fn pending(&self) -> bool {
        self.slots.iter().any(|slot| slot.position.is_some())
    }

    pub fn flush(&mut self, now: u64, mut play: impl FnMut(Option<&[u8]>)) {
        for _ in 0..self.slots.len() {
            let slot = self
                .slots
                .iter()
                .position(|s| s.position == Some(self.next));
            if let Some(i) = slot
                && self.slots[i].packet.complete()
            {
                let ready = &self.slots[i];
                self.last_capture = ready.captured;
                play(Some(ready.packet.data()));
            } else if self.slots.iter().any(|s| {
                s.position.is_some_and(|p| {
                    p.wrapping_sub(self.next) / self.samples >= 2
                        || now.saturating_sub(s.since) >= 10_000
                })
            }) {
                self.stats.packet_count_fec_failed =
                    self.stats.packet_count_fec_failed.wrapping_add(1);
                self.state.lost = self.state.lost.wrapping_add(1);
                self.state.unrepaired = self.state.unrepaired.wrapping_add(1);
                play(None);
            } else {
                break;
            }
            if let Some(i) = slot {
                self.slots[i].position = None;
            }
            self.state.shards = self.state.shards.wrapping_add(1);
            self.next = self.next.wrapping_add(self.samples);
        }
    }
}
