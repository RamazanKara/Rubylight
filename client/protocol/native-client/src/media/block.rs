//! Storage grows with received bytes, never with an offset or a parity count.
//! A block stops accepting bytes as soon as it has enough to decode. Only a
//! damaged block needs the contiguous repair workspace (at most 255 datagrams).

use nightjar_engine::fec::{MAX_SHARDS, ReedSolomon};
use rubylight_native::wire::{
    feedback::{MAX_MISSING, Missing},
    picture::{MAX_PICTURE, PictureHead, Shard},
};

const ABSENT: u32 = u32::MAX;
pub(super) const REUSE_BYTES: usize = 4 << 20;

// Vec's normal geometric growth can nearly double the picture limit. Keep
// amortized growth for ordinary frames and stop at the physical bound.
fn reserve(data: &mut Vec<u8>, needed: usize) -> Option<()> {
    if needed > MAX_PICTURE {
        return None;
    }
    if data.capacity() < needed {
        let capacity = needed.max((data.capacity() * 2).min(MAX_PICTURE));
        data.reserve_exact(capacity - data.len());
    }
    Some(())
}

pub(super) struct Block {
    first: Shard,
    size: usize,
    at: [u32; MAX_SHARDS],
    count: u8,
    lost: u8,
}

#[derive(Default)]
pub(super) struct Repair {
    code: Option<ReedSolomon>,
    work: Vec<u8>,
}

impl Block {
    fn new(first: Shard, size: usize) -> Self {
        Self {
            first,
            size,
            at: [ABSENT; MAX_SHARDS],
            count: 0,
            lost: first.data,
        }
    }

    fn length(&self) -> usize {
        self.size * usize::from(self.first.data) - usize::from(self.first.padding)
    }

    fn add(
        &mut self,
        data: &mut Vec<u8>,
        shard: Shard,
        bytes: &[u8],
        repair: &mut Repair,
    ) -> Option<bool> {
        if self.size != bytes.len()
            || (Shard {
                index: shard.index,
                ..self.first
            }) != shard
        {
            return None;
        }
        let index = usize::from(shard.index);
        if self.count == shard.data || self.at[index] != ABSENT {
            return Some(false);
        }
        let needed = data.len() + bytes.len();
        reserve(data, needed)?;
        self.at[index] = data.len() as u32;
        data.extend_from_slice(bytes);
        self.count += 1;
        if !shard.is_parity() {
            self.lost -= 1;
        }
        if self.count < shard.data {
            return Some(false);
        }
        if self.lost != 0 {
            self.repair(data, repair)?;
        }
        Some(true)
    }

    fn repair(&mut self, data: &mut [u8], repair: &mut Repair) -> Option<()> {
        let n = usize::from(self.first.data);
        let m = usize::from(self.first.parity);
        let code = match &mut repair.code {
            Some(code) => {
                code.renew(n, m).then_some(())?;
                code
            }
            cell => cell.insert(ReedSolomon::new(n, m)?),
        };
        repair.work.resize((n + m) * self.size, 0);
        let mut shards: [&mut [u8]; MAX_SHARDS] = std::array::from_fn(|_| &mut [] as &mut [u8]);
        let mut missing = [true; MAX_SHARDS];
        for (i, dst) in repair.work.chunks_exact_mut(self.size).enumerate() {
            if self.at[i] != ABSENT {
                let pos = self.at[i] as usize;
                dst.copy_from_slice(&data[pos..pos + self.size]);
                missing[i] = false;
            }
            shards[i] = dst;
        }
        code.decode(&mut shards, &missing, self.size).ok()?;
        // Reuse the received parity slots. They have served their purpose.
        let (original, parity) = self.at.split_at_mut(n);
        let mut spare = parity.iter().copied().filter(|&p| p != ABSENT);
        for (at, shard) in original.iter_mut().zip(shards) {
            if *at == ABSENT {
                *at = spare.next()?;
                let pos = *at as usize;
                data[pos..pos + self.size].copy_from_slice(shard);
            }
        }
        Some(())
    }

    fn ranges(&self, track: u16, out: &mut Vec<Missing>) {
        if self.count == self.first.data {
            return;
        }
        let mut index = 0;
        while index < self.first.data && out.len() < MAX_MISSING {
            let first = index;
            while index < self.first.data && self.at[usize::from(index)] == ABSENT {
                index += 1;
            }
            if index != first {
                out.push(Missing {
                    track,
                    picture: self.first.picture,
                    block: self.first.block,
                    first,
                    shards: index - first,
                });
            } else {
                index += 1;
            }
        }
    }
}

/// One incomplete picture, bounded by 32 MiB including padding.
#[derive(Default)]
pub(super) struct Assembly {
    pub number: u32,
    pub since: u64,
    pub epoch: u16,
    pub gap: bool,
    blocks: Vec<Option<Block>>,
    data: Vec<u8>,
    padded: usize,
    length: usize,
    finished: u8,
}

impl Assembly {
    pub fn retire(&mut self) {
        self.number = 0;
        self.data.clear();
        if self.data.capacity() > REUSE_BYTES {
            self.data = Vec::new();
        }
    }

    pub fn reset(&mut self, shard: Shard, epoch: u16, now: u64) {
        self.number = shard.picture;
        self.epoch = epoch;
        self.since = now;
        self.blocks.clear();
        self.blocks.resize_with(usize::from(shard.blocks), || None);
        self.data.clear();
        self.padded = 0;
        self.length = 0;
        self.finished = 0;
        self.gap = false;
    }

    pub fn add(&mut self, shard: Shard, bytes: &[u8], repair: &mut Repair) -> Option<bool> {
        if self.blocks.len() != usize::from(shard.blocks) {
            return None;
        }
        let entry = &mut self.blocks[usize::from(shard.block)];
        if entry.is_none() {
            let block = Block::new(shard, bytes.len());
            // A parity shard occupies the slot of the data it can replace.
            let padded = self.padded + bytes.len() * usize::from(shard.data);
            if padded > MAX_PICTURE {
                return None;
            }
            self.padded = padded;
            self.length += block.length();
            *entry = Some(block);
        }
        let block = entry.as_mut()?;
        if block.add(&mut self.data, shard, bytes, repair)? {
            self.finished += 1;
        } else if shard.index + 1 == shard.data + shard.parity && block.count < shard.data {
            self.gap = true;
        }
        Some(self.finished == shard.blocks)
    }

    pub fn missing(&self, track: u16, out: &mut Vec<Missing>) {
        for block in self.blocks.iter().flatten() {
            block.ranges(track, out);
        }
    }

    /// Data, lost on arrival, still lost. Parity arriving after completion is not loss.
    pub fn counts(&self) -> (u32, u32, u32) {
        let (mut total, mut lost, mut missing) = (0, 0, 0);
        for b in self.blocks.iter().flatten() {
            total += u32::from(b.first.data);
            lost += u32::from(b.lost);
            missing += u32::from(b.first.data - b.count);
        }
        (total, lost, missing)
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) -> Option<PictureHead> {
        self.blocks
            .sort_unstable_by_key(|b| b.as_ref().map(|b| b.first.offset));
        let first = self.blocks.first()?.as_ref()?;
        let mut header = [0; 255 * 4];
        let head_len = usize::from(self.data[first.at[0] as usize]) * 4;
        if head_len >= self.length {
            return None;
        }
        let mut written = 0;
        out.clear();
        reserve(out, self.length)?;
        for block in self.blocks.iter().flatten() {
            if written != block.first.offset as usize {
                return None;
            }
            let mut left = block.length();
            for &at in &block.at[..usize::from(block.first.data)] {
                let pos = at as usize;
                let n = left.min(block.size);
                let take = n.min(head_len.saturating_sub(written));
                if take != 0 {
                    header[written..written + take].copy_from_slice(&self.data[pos..pos + take]);
                }
                out.extend_from_slice(&self.data[pos + take..pos + n]);
                written += n;
                left -= n;
            }
        }
        PictureHead::decode(&header[..head_len]).map(|(head, _)| head)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_blocks_cannot_reserve_more_than_the_picture_limit() {
        let mut slot = Assembly::default();
        let mut repair = Repair::default();
        // 129 full 255-shard blocks of 1024 bytes cross the 32 MiB
        // physical bound, even with one byte left per final shard.
        let first = Shard {
            picture: 1,
            blocks: 129,
            data: 255,
            padding: 1023,
            ..Default::default()
        };
        slot.reset(first, 1, 0);
        for block in 0..129u8 {
            let shard = Shard {
                block,
                offset: u32::from(block) * (255 * 1024 - 1023),
                ..first
            };
            assert!(shard.fits(1024));
            let result = slot.add(shard, &[0; 1024], &mut repair);
            assert_eq!(result, if block == 128 { None } else { Some(false) });
        }
    }

    #[test]
    fn large_slots_are_released_and_growth_stops_at_the_bound() {
        let mut slot = Assembly::default();
        reserve(&mut slot.data, MAX_PICTURE / 2 + 1).unwrap();
        reserve(&mut slot.data, MAX_PICTURE / 2 + 2).unwrap();
        assert_eq!(slot.data.capacity(), MAX_PICTURE);
        assert!(reserve(&mut slot.data, MAX_PICTURE + 1).is_none());
        slot.retire();
        assert_eq!(slot.data.capacity(), 0);
        reserve(&mut slot.data, 4096).unwrap();
        slot.retire();
        assert_eq!(slot.data.capacity(), 4096);
    }

    #[test]
    fn padding_cannot_take_a_whole_shard() {
        let shard = Shard {
            picture: 1,
            blocks: 1,
            data: 3,
            padding: 1024,
            ..Default::default()
        };
        assert!(!shard.fits(1024));
    }
}
