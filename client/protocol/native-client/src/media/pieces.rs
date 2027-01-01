//! Sound packets and per-picture items have the same fragmentation rule.
//! Keep the last piece separately until the stride is known.

use rubylight_native::wire::datagram::{Beside, MAX_BESIDE, MAX_BESIDE_PIECES, item};

#[derive(Default)]
pub(super) struct Pieces {
    count: u8,
    seen: u64,
    stride: usize,
    bytes: Vec<u8>,
    last: Vec<u8>,
}

impl Pieces {
    pub fn reset(&mut self, count: u8) {
        self.count = count;
        self.seen = 0;
        self.stride = 0;
        self.bytes.clear();
        self.last.clear();
    }

    pub fn add(&mut self, i: u8, count: u8, bytes: &[u8], limit: usize) -> bool {
        if i >= count
            || count != self.count
            || count > 64
            || bytes.is_empty()
            || bytes.len() > limit
        {
            return false;
        }
        let bit = 1u64 << i;
        if self.seen & bit != 0 {
            return false;
        }
        if i + 1 == count {
            if self.bytes.len() + bytes.len() > limit {
                return false;
            }
            self.last.extend_from_slice(bytes);
        } else {
            let end = bytes.len() * usize::from(count - 1);
            if end + self.last.len().max(1) > limit
                || (self.stride != 0 && bytes.len() != self.stride)
            {
                return false;
            }
            self.stride = bytes.len();
            self.bytes.resize(end, 0);
            let start = usize::from(i) * self.stride;
            self.bytes[start..start + self.stride].copy_from_slice(bytes);
        }
        self.seen |= bit;
        if self.complete() && count > 1 {
            self.bytes.extend_from_slice(&self.last);
        }
        true
    }

    pub fn complete(&self) -> bool {
        self.count > 0 && self.seen.count_ones() == u32::from(self.count)
    }

    pub fn data(&self) -> &[u8] {
        if self.count == 1 {
            &self.last
        } else {
            &self.bytes
        }
    }
}

#[derive(Default)]
struct Item {
    id: Option<(u32, u16, u16)>,
    parts: Pieces,
}

/// Five defined items per picture. Metadata can precede its picture and never delays it.
#[derive(Default)]
pub(super) struct Items([Item; 5]);

impl Items {
    pub fn push(&mut self, epoch: u16, piece: Beside<'_>) {
        if !(item::CURSOR..=item::MOTION).contains(&piece.item) || piece.pieces > MAX_BESIDE_PIECES
        {
            return;
        }
        let entry = &mut self.0[usize::from(piece.item - item::CURSOR)];
        let id = (piece.picture, epoch, piece.revision);
        if entry.id != Some(id) {
            entry.id = Some(id);
            entry.parts.reset(piece.pieces);
        }
        entry
            .parts
            .add(piece.piece, piece.pieces, piece.bytes, MAX_BESIDE);
    }

    pub fn take(&mut self, picture: u32, epoch: u16, mut each: impl FnMut(u8, u16, &[u8])) {
        for (i, entry) in self.0.iter_mut().enumerate() {
            if let Some((number, e, revision)) = entry.id
                && number == picture
                && epoch == e
            {
                if entry.parts.complete() {
                    each(item::CURSOR + i as u8, revision, entry.parts.data());
                }
                entry.id = None;
            }
        }
    }
}
