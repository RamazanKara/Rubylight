//! Two adjacent pictures in flight for packet reordering. Never wait for parity
//! after all data has arrived. An epoch may first be announced by its keyframe.
use super::{
    block::{Assembly, REUSE_BYTES, Repair},
    pieces::Items,
};
use nightjar_engine::video::{FrameBytes, VideoStats, is_before32};
use rubylight_native::wire::{
    datagram::{Beside, MAX_DATAGRAM, PartHead, kind, newer},
    feedback::{Missing, Need, TrackState},
    picture::{PictureHead, PictureKind, Shard},
};
use std::sync::Arc;

const KEEP_US: u64 = 50_000;

pub struct Picture {
    pub number: u32,
    pub epoch: u16,
    pub head: PictureHead,
    pub received_us: u64,
    pub data: FrameBytes,
}

pub struct Video {
    pub state: TrackState,
    pub stats: VideoStats,
    slots: [Assembly; 2],
    items: [Items; 2],
    repair: Repair,
    spare: Vec<Arc<Vec<u8>>>,
    last: Option<u32>,
    anchor: Option<u32>,
    pub(super) gap: bool,
    idr_only: bool,
}

impl Video {
    pub fn new(track: u16, epoch: u16) -> Self {
        Self {
            state: TrackState {
                track,
                epoch,
                need: Need::Keyframe,
                ..Default::default()
            },
            stats: VideoStats::default(),
            slots: Default::default(),
            items: Default::default(),
            repair: Default::default(),
            spare: Vec::with_capacity(4),
            last: None,
            anchor: None,
            gap: false,
            idr_only: false,
        }
    }

    // A queued decoder can finish an older picture after the epoch or
    // connection changed. Only report references from this anchor onwards.
    pub(crate) fn decoded(&mut self, number: u32) {
        if let (Some(first), Some(last)) = (self.anchor, self.last)
            && !is_before32(number, first)
            && !is_before32(last, number)
        {
            self.state.have = number;
        }
    }

    pub(crate) fn refresh(&mut self) {
        self.state.need = Need::Keyframe;
        self.gap = true;
    }

    pub(crate) fn idr_only(&mut self) {
        self.idr_only = true;
        self.refresh();
    }

    pub fn change(&mut self, epoch: u16) {
        if newer(epoch, self.state.epoch) {
            self.state.epoch = epoch;
            self.state.need = Need::Keyframe;
            self.state.have = 0;
            // The PC restarts numbering at one on resume. Its keyframe
            // can win the race with TrackChanged on the urgent stream.
            self.last = None;
            self.anchor = None;
            for slot in &mut self.slots {
                if slot.epoch != epoch {
                    slot.retire();
                }
            }
        }
    }

    fn accepts(&self, head: PartHead, picture: u32) -> bool {
        head.track == self.state.track
            && picture != 0
            && (newer(head.epoch, self.state.epoch)
                || (head.epoch == self.state.epoch
                    && self.last.is_none_or(|last| is_before32(last, picture))))
    }

    pub fn beside(&mut self, head: PartHead, piece: Beside<'_>) {
        if head.kind == kind::BESIDE && self.accepts(head, piece.picture) {
            self.items[piece.picture as usize % 2].push(head.epoch, piece);
        }
    }

    pub fn metadata(&mut self, picture: &Picture, each: impl FnMut(u8, u16, &[u8])) {
        self.items[picture.number as usize % 2].take(picture.number, picture.epoch, each);
    }

    fn retire(&mut self, at: usize, failed: bool) {
        let slot = &mut self.slots[at];
        if slot.number == 0 {
            return;
        }
        let (total, lost, missing) = slot.counts();
        self.state.shards = self.state.shards.wrapping_add(total);
        self.state.lost = self.state.lost.wrapping_add(lost);
        self.state.unrepaired = self.state.unrepaired.wrapping_add(missing);
        self.stats.packets_recovered += u64::from(lost - missing);
        if failed {
            self.stats.frame_drops += 1;
            self.gap = true;
            if self.state.need == Need::Nothing {
                self.state.need = if self.idr_only || self.state.have == 0 {
                    Need::Keyframe
                } else {
                    Need::After
                };
            }
        }
        slot.retire();
    }

    pub fn expire(&mut self, now: u64) {
        for i in 0..2 {
            if now.saturating_sub(self.slots[i].since) >= KEEP_US {
                self.retire(i, true);
            }
        }
    }

    pub fn missing(&self, out: &mut Vec<Missing>) {
        for slot in &self.slots {
            if slot.number != 0 && slot.gap {
                slot.missing(self.state.track, out);
            }
        }
    }

    pub fn push(
        &mut self,
        head: PartHead,
        shard: Shard,
        bytes: &[u8],
        now: u64,
    ) -> Option<Picture> {
        if head.kind != shard.kind()
            || bytes.len() > MAX_DATAGRAM
            || !shard.fits(bytes.len())
            || !self.accepts(head, shard.picture)
        {
            return None;
        }
        self.change(head.epoch);
        self.stats.packets_received += 1;
        if shard.is_parity() {
            self.stats.packet_count_fec = self.stats.packet_count_fec.wrapping_add(1);
        } else {
            self.stats.packet_count_video = self.stats.packet_count_video.wrapping_add(1);
        }
        let i = shard.picture as usize % 2;
        let other = 1 - i;
        let number = self.slots[i].number;
        if number != shard.picture {
            if number != 0 && is_before32(shard.picture, number) {
                return None;
            }
            self.retire(i, true);
            self.slots[i].reset(shard, head.epoch, now);
            if self.slots[other].number != 0 && is_before32(self.slots[other].number, shard.picture)
            {
                self.slots[other].gap = true;
                self.gap = true;
            }
        }
        let slot = &mut self.slots[i];
        if slot.epoch != head.epoch {
            return None;
        }
        let gap = slot.gap;
        let complete = slot.add(shard, bytes, &mut self.repair);
        self.gap |= !gap && slot.gap;
        match complete {
            None => {
                self.retire(i, true);
                return None;
            }
            Some(false) => return None,
            Some(true) => {}
        }
        let mut data = self.spare.pop().unwrap_or_default();
        let parsed = slot.finish(Arc::get_mut(&mut data)?);
        let received_us = slot.since;
        self.retire(i, parsed.is_none());
        let Some(parsed) = parsed else {
            self.keep(data);
            return None;
        };
        if self.slots[other].number != 0 && is_before32(self.slots[other].number, shard.picture) {
            self.retire(other, true);
        }
        if self
            .last
            .is_some_and(|last| last.wrapping_add(1) != shard.picture)
            && self.state.need == Need::Nothing
        {
            self.state.need = if self.idr_only || self.state.have == 0 {
                Need::Keyframe
            } else {
                Need::After
            };
            self.gap = true;
        }
        let usable = match parsed.kind {
            PictureKind::Keyframe => true,
            PictureKind::Recovery => {
                self.state.need != Need::Keyframe && !is_before32(self.state.have, parsed.reference)
            }
            PictureKind::Follows => self.state.need == Need::Nothing,
        };
        if !usable {
            self.gap = true;
            self.stats.frame_drops += 1;
            self.keep(data);
            return None;
        }
        self.state.need = Need::Nothing;
        if parsed.kind == PictureKind::Keyframe {
            self.anchor = Some(shard.picture);
            self.state.have = 0;
        }
        self.last = Some(shard.picture);
        self.stats.frames_completed += 1;
        self.stats.newest_frame = shard.picture;
        Some(Picture {
            number: shard.picture,
            epoch: head.epoch,
            head: parsed,
            received_us,
            data: FrameBytes::seal(data),
        })
    }

    pub fn recycle(&mut self, picture: Picture) {
        self.recycle_data(picture.data);
    }

    fn keep(&mut self, data: Arc<Vec<u8>>) {
        if self.spare.len() < 4 && data.capacity() <= REUSE_BYTES {
            self.spare.push(data);
        }
    }

    pub(crate) fn recycle_data(&mut self, bytes: FrameBytes) {
        if let Some(data) = bytes.reclaim() {
            self.keep(data);
        }
    }
}
