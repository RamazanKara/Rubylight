//! The encode pool's slot bookkeeping as a value: where the drain worker's pass writes, which
//! frame the encoder takes next, which slot a recovery frame re-encodes, and when a bypass hold
//! ends.
//!
//! Adapted from punktfunk's `pf-driver-proto` `encode/slots.rs` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>).
//!
//! A slot sits in exactly one of `free`, the queue or `encoding`. The stash names the newest
//! frame the encoder took and is re-encoded only while its slot is idle in `free` with nothing
//! queued. [`DIRECT`] names the acquired surface itself: it is queued only while held, never
//! sits in `free` and never reaches a copy pass.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Which slot a keyframe request re-encodes when the desktop composed nothing: `stash`, the
/// newest slot the encode thread took, but only while `queued` is 0 and the slot sits in `idle`.
#[must_use]
pub fn republish_slot(stash: Option<usize>, queued: usize, idle: &[usize]) -> Option<usize> {
    stash.filter(|s| queued == 0 && idle.contains(s))
}

/// Where the drain worker's pass writes. A free slot always wins; with none left the oldest
/// queued frame is overwritten, so under back-pressure the encoder takes the freshest composed
/// picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferSlot {
    Free(usize),
    Recycle { slot: usize, lost: bool },
}

/// [`OfferSlot`] for a pool with `free` and `oldest_full`, `live` while an encode thread consumes.
#[must_use]
pub fn offer_slot(
    free: Option<usize>,
    oldest_full: Option<usize>,
    live: bool,
) -> Option<OfferSlot> {
    match (free, oldest_full) {
        (Some(slot), _) => Some(OfferSlot::Free(slot)),
        (None, Some(slot)) => Some(OfferSlot::Recycle { slot, lost: live }),
        (None, None) => None,
    }
}

/// The bypass hold's debt. Once a hold timeout takes a surface back early, the late release
/// the encoder still owes for it settles here instead of freeing a newer hold; while one is
/// owed no new hold starts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BypassHold {
    owed: u32,
}

impl BypassHold {
    pub fn timed_out(&mut self) {
        self.owed += 1;
    }

    #[must_use]
    pub const fn may_hold(&self) -> bool {
        self.owed == 0
    }

    #[must_use]
    pub fn released(&mut self) -> bool {
        if self.owed == 0 {
            return true;
        }
        self.owed -= 1;
        false
    }

    pub fn clear(&mut self) {
        self.owed = 0;
    }
}

/// The slot number of a frame that is the acquired surface itself, in no pool slot.
pub const DIRECT: usize = usize::MAX;

/// `(slot, PresentDisplayQPCTime, source_seq)`: a queued frame, or the stash.
pub type Queued = (usize, u64, u64);

/// Where [`Slots::offer`] puts the drain worker's next surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Copy into `slot`, already removed from `free`/`full`.
    Slot {
        slot: usize,
        recycled_drop: Option<u64>,
    },
    /// The encoder reads the acquired surface directly in place: hold it and queue [`DIRECT`].
    Direct,
    /// No slot and no hold available. Counted; returns the new drop total.
    Drop(u64),
}

/// One monitor's in-driver encode pool bookkeeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slots {
    free: Vec<usize>,
    full: VecDeque<Queued>,
    encoding: Vec<usize>,
    stash: Option<Queued>,
    live: bool,
    held: bool,
    owed: BypassHold,
    dropped: u64,
}

impl Slots {
    #[must_use]
    pub fn new(n: usize) -> Self {
        Self {
            free: (0..n).collect(),
            full: VecDeque::new(),
            encoding: Vec::new(),
            stash: None,
            live: false,
            held: false,
            owed: BypassHold::default(),
            dropped: 0,
        }
    }

    pub fn drop_one(&mut self) -> u64 {
        self.dropped += 1;
        self.dropped
    }

    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    #[must_use]
    pub const fn is_held(&self) -> bool {
        self.held
    }

    pub fn offer(&mut self, may_bypass: impl FnOnce() -> bool) -> Place {
        if self.held {
            return Place::Drop(self.drop_one());
        }
        if self.live && self.owed.may_hold() && may_bypass() {
            return Place::Direct;
        }
        let free_top = self.free.last().copied();
        let oldest = self.full.front().map(|f| f.0);
        match offer_slot(free_top, oldest, self.live) {
            Some(OfferSlot::Free(slot)) => {
                self.free.pop();
                Place::Slot {
                    slot,
                    recycled_drop: None,
                }
            }
            Some(OfferSlot::Recycle { slot, lost }) => {
                self.full.pop_front();
                let recycled_drop = lost.then(|| self.drop_one());
                Place::Slot {
                    slot,
                    recycled_drop,
                }
            }
            None => Place::Drop(self.drop_one()),
        }
    }

    pub fn pass_failed(&mut self, slot: usize) -> u64 {
        self.free.push(slot);
        self.drop_one()
    }

    pub fn queue(&mut self, slot: usize, qpc: u64, seq: u64) {
        if slot == DIRECT {
            self.held = true;
        } else {
            self.free.retain(|&s| s != slot);
        }
        self.full.push_back((slot, qpc, seq));
    }

    #[must_use]
    pub fn has_full(&self) -> bool {
        !self.full.is_empty()
    }

    #[must_use]
    pub fn newest_seq(&self) -> Option<u64> {
        self.full.back().map(|f| f.2)
    }

    #[must_use]
    pub fn still_slot(&self) -> Option<usize> {
        if self.full.is_empty() {
            self.free.last().copied()
        } else {
            None
        }
    }

    /// Reserves an idle slot exclusively for retaining a copy of the direct surface so
    /// `republish` / `hand_out` cannot read it concurrently while the GPU copy runs.
    #[must_use]
    pub fn reserve_still_slot(&mut self) -> Option<usize> {
        if self.full.is_empty() {
            self.free.pop()
        } else {
            None
        }
    }

    /// Returns a slot reserved by [`Self::reserve_still_slot`] back to `free` and records it as
    /// the retained snapshot when `copied` succeeded and no newer frame queued meanwhile.
    pub fn finish_retain(&mut self, slot: usize, seq: u64, copied: bool) -> bool {
        if !self.free.contains(&slot) {
            self.free.push(slot);
        }
        if copied && self.full.is_empty() {
            self.stash = Some((slot, 0, seq));
            true
        } else {
            false
        }
    }

    pub fn retained(&mut self, slot: usize, seq: u64) {
        self.stash = Some((slot, 0, seq));
    }

    pub fn set_live(&mut self, live: bool) -> bool {
        self.live = live;
        if live {
            while self.full.len() > 1 {
                if let Some((slot, ..)) = self.full.pop_front() {
                    self.free.push(slot);
                }
            }
            return false;
        }
        self.owed.clear();
        self.unhold()
    }

    pub fn take_within(&mut self, budget: usize) -> (Option<Queued>, u64, bool) {
        let mut shed = 0;
        let mut unhold = false;
        if budget == 0 {
            if self.full.iter().any(|f| f.0 == DIRECT) {
                unhold = self.unhold();
                shed = 1;
            }
            return (None, shed, unhold);
        }
        while self.full.len() > budget {
            let Some((slot, ..)) = self.full.pop_front() else {
                break;
            };
            if slot == DIRECT {
                unhold |= core::mem::take(&mut self.held);
            } else {
                self.free.push(slot);
            }
            shed += 1;
        }
        let f = self.full.pop_front();
        if let Some(f) = f {
            self.encoding.push(f.0);
            self.stash = Some(f);
        }
        (f, shed, unhold)
    }

    #[must_use]
    pub fn republish(&self) -> Option<Queued> {
        let (slot, _, seq) = self.stash?;
        republish_slot(Some(slot), self.full.len(), &self.free)?;
        Some((slot, 0, seq))
    }

    pub fn hand_out(&mut self, slot: usize) {
        self.free.retain(|&s| s != slot);
        self.encoding.push(slot);
    }

    pub fn release(&mut self, slot: usize) -> bool {
        if slot == DIRECT {
            if let Some(i) = self.encoding.iter().position(|&s| s == DIRECT) {
                self.encoding.swap_remove(i);
            }
            return self.owed.released() && self.unhold();
        }
        self.encoding.retain(|&s| s != slot);
        if !self.free.contains(&slot) {
            self.free.push(slot);
        }
        false
    }

    pub fn reclaim(&mut self) -> bool {
        for slot in core::mem::take(&mut self.encoding) {
            if slot != DIRECT && !self.free.contains(&slot) {
                self.free.push(slot);
            }
        }
        self.owed.clear();
        self.live = false;
        self.unhold()
    }

    pub fn hold_timed_out(&mut self) -> Option<u64> {
        if !self.unhold() {
            return None;
        }
        if self.encoding.contains(&DIRECT) {
            self.owed.timed_out();
        }
        Some(self.drop_one())
    }

    fn unhold(&mut self) -> bool {
        self.full.retain(|f| f.0 != DIRECT);
        core::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOTS: usize = 3;

    fn compose(s: &mut Slots, bypass: bool, seq: u64) -> Place {
        let place = s.offer(|| bypass);
        match place {
            Place::Slot { slot, .. } => s.queue(slot, seq * 10, seq),
            Place::Direct => s.queue(DIRECT, seq * 10, seq),
            Place::Drop(_) => {}
        }
        place
    }

    fn live() -> Slots {
        let mut s = Slots::new(SLOTS);
        s.set_live(true);
        s
    }

    fn conserved(s: &Slots) {
        let mut all: Vec<usize> = s.free.clone();
        all.extend(s.full.iter().map(|f| f.0).filter(|&i| i != DIRECT));
        all.extend(s.encoding.iter().copied().filter(|&i| i != DIRECT));
        all.sort_unstable();
        assert_eq!(all, (0..SLOTS).collect::<Vec<_>>(), "{s:?}");
    }

    #[test]
    fn recycle_and_free_slot_invariants() {
        let mut s = live();
        for seq in 1..=3 {
            compose(&mut s, false, seq);
            conserved(&s);
        }
        let Place::Slot {
            slot,
            recycled_drop,
        } = compose(&mut s, false, 4)
        else {
            panic!("full pool recycles");
        };
        assert_eq!((slot, recycled_drop), (2, Some(1)));
        conserved(&s);
    }

    #[test]
    fn direct_bypass_hold_debt_and_reclaim() {
        let mut s = live();
        assert_eq!(compose(&mut s, true, 1), Place::Direct);
        assert_eq!(s.offer(|| true), Place::Drop(1));
        assert_eq!(s.take_within(1).0, Some((DIRECT, 10, 1)));
        assert_eq!(s.hold_timed_out(), Some(2));
        // While debt is owed, next frame copies into a slot instead of bypassing.
        assert!(matches!(compose(&mut s, true, 2), Place::Slot { .. }));
        s.take_within(1);
        assert!(!s.release(DIRECT));
        s.release(2);
        // Debt settled: bypass resumes.
        assert_eq!(compose(&mut s, true, 3), Place::Direct);
        s.take_within(1);
        assert!(s.reclaim());
        assert!(!s.is_held());
        conserved(&s);
    }

    #[test]
    fn keyframe_republish_only_when_stash_idle_and_queue_empty() {
        let mut s = live();
        compose(&mut s, false, 1);
        let (Some((slot, ..)), ..) = s.take_within(1) else {
            panic!("queued");
        };
        assert_eq!(s.republish(), None);
        s.release(slot);
        assert_eq!(s.republish(), Some((slot, 0, 1)));
        s.hand_out(slot);
        assert_eq!(s.republish(), None);
        s.release(slot);
        conserved(&s);
    }

    #[test]
    fn reserve_still_slot_excludes_slot_from_republish_until_finish_retain() {
        let mut s = live();
        compose(&mut s, false, 1);
        let (Some((slot, ..)), ..) = s.take_within(1) else {
            panic!("queued");
        };
        s.release(slot);
        assert_eq!(s.republish(), Some((slot, 0, 1)));
        let reserved = s.reserve_still_slot().expect("idle slot reserved");
        assert_eq!(reserved, slot);
        // While retaining the GPU copy into `reserved`, `republish` must not hand out that slot.
        assert_eq!(s.republish(), None);
        assert!(s.finish_retain(reserved, 2, true));
        assert_eq!(s.republish(), Some((reserved, 0, 2)));
        conserved(&s);
    }
}
