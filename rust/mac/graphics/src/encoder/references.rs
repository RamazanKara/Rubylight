//! Map VideoToolbox's opaque long-term reference tokens to the pictures a client confirmed.

use butterpollo_media_policy::{
    bitstream::ClientView,
    ltr::{Counter, Repair},
};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Feedback {
    wire: u64,
    pub token: i64,
    /// Only a loss asks the encoder to refresh. Other frames just pass back a confirmation.
    pub first_lost: Option<u64>,
}

#[derive(Default)]
pub(super) struct References {
    sent: u32,
    marks: VecDeque<Mark>,
    pending: Option<Feedback>,
}

struct Mark {
    wire: u64,
    token: i64,
    confirmed: bool,
}

impl References {
    pub fn starting_at(next: u64) -> Self {
        Self {
            sent: (next as u32).wrapping_sub(1),
            ..Self::default()
        }
    }

    pub fn next(&mut self) -> (u64, Option<Feedback>) {
        let wire = self.sent.wrapping_add(1);
        if wire == 0 {
            self.pending = None;
            self.marks.clear();
        }
        (wire.into(), self.pending.take())
    }

    /// Only the final encode goes on the wire. An omission or an attempt that
    /// exceeded the cap gets neither a number nor a place in the history.
    pub fn record(
        &mut self,
        keyframe: bool,
        token: Option<i64>,
        repaired_from: Option<u64>,
    ) -> bool {
        self.sent = self.sent.wrapping_add(1);
        if keyframe {
            self.marks.clear();
            self.pending = None;
        } else if let Some(anchor) = repaired_from {
            // Only the anchor survives a refresh, including when the client
            // loses the refresh itself. Discard any intervening marks too.
            self.marks.retain(|mark| mark.wire == anchor);
            self.pending = self.pending.filter(|next| next.wire == anchor);
        }
        // VideoToolbox normally asks every ten pictures. After a refresh it
        // can ask on every picture even when we pass each confirmation back.
        // Keep the original spacing on the control channel and in the history.
        if let Some(token) = token
            && self.sent != 0
            && self
                .marks
                .back()
                .is_none_or(|last| u64::from(self.sent) >= last.wire + 10)
        {
            if self.marks.len() == 16 {
                self.marks.pop_front();
            }
            self.marks.push_back(Mark {
                wire: self.sent.into(),
                token,
                confirmed: false,
            });
            return true;
        }
        false
    }

    pub fn acknowledge(&mut self, repair: &Repair) {
        if !repair.engaged {
            return;
        }
        for &wire in &repair.confirmed {
            if let Some(mark) = self.marks.iter_mut().find(|mark| mark.wire == wire) {
                mark.confirmed = true;
                if !self.pending.is_some_and(|next| next.first_lost.is_some()) {
                    self.pending = Some(Feedback {
                        wire,
                        token: mark.token,
                        first_lost: None,
                    });
                }
            }
        }
    }

    /// The first loss starts acknowledgements. Until one arrives the host
    /// still asks for an IDR. Never infer receipt from a token alone.
    pub fn repair(&mut self, first: u64, last: u64, queued: usize) -> bool {
        self.pending = None;
        if first == 0 || first > last || last > u64::from(self.sent) {
            return false;
        }
        self.marks.retain(|mark| mark.wire < first);
        let next = u64::from(self.sent) + queued as u64 + 1;
        if next > u64::from(u32::MAX) {
            return false;
        }
        let Some(mark) = self
            .marks
            .iter()
            .rev()
            .find(|mark| mark.confirmed && Counter::PictureOrder.follows(mark.wire, next))
        else {
            return false;
        };
        self.pending = Some(Feedback {
            wire: mark.wire,
            token: mark.token,
            first_lost: Some(first),
        });
        true
    }
}

impl Feedback {
    pub fn anchor(self) -> Option<u64> {
        self.first_lost.map(|_| self.wire)
    }
}

/// A successful refresh call alone does not say which picture the driver used.
/// Follow the decoder's actual reference set, rewinding it to before each gap.
pub(super) fn verified(
    view: &mut ClientView,
    wire: u64,
    bytes: &[u8],
    feedback: Option<Feedback>,
) -> bool {
    if let Some(first) = feedback.and_then(|ack| ack.first_lost)
        && !view.missed(first)
    {
        return false;
    }
    let anchor = feedback.and_then(Feedback::anchor);
    match view.picture(wire, bytes, bytes, anchor) {
        Ok(predicted) => predicted || anchor.is_none(),
        Err(error) => {
            tracing::debug!(%error, wire, "cannot verify the HEVC reference pictures");
            *view = ClientView::default();
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ack(refs: &mut References, wire: u64) {
        refs.acknowledge(&Repair {
            engaged: true,
            confirmed: vec![wire],
        });
    }

    #[test]
    fn only_a_confirmed_picture_before_the_gap_can_repair_it() {
        let mut refs = References::starting_at(101);
        for n in 101..=121 {
            let token = match n {
                101 => Some(0),
                111 => Some(47),
                121 => Some(53),
                _ => None,
            };
            refs.record(n == 101, token, None);
        }
        for wire in [100, 112, 121] {
            ack(&mut refs, wire);
        }
        assert!(!refs.repair(112, 121, 0));
        ack(&mut refs, 101);
        ack(&mut refs, 111);
        assert!(refs.repair(112, 121, 0));
        assert_eq!(refs.pending.unwrap().token, 47);
        assert!(!refs.repair(121, 112, 0));
        assert!(refs.pending.is_none());
        assert!(refs.repair(111, 121, 0));
        assert_eq!(refs.pending.unwrap().token, 0);
        refs.record(true, None, None);
        assert!(refs.pending.is_none());
        assert!(!refs.repair(121, 122, 0));
    }

    #[test]
    fn a_late_confirmation_cannot_resurrect_a_lost_or_replaced_picture() {
        for first in [55, 58] {
            let mut refs = References::starting_at(61);
            // Inject the two outstanding marks independently of normal spacing.
            for wire in [50, 56] {
                refs.marks.push_back(Mark {
                    wire,
                    token: wire as i64,
                    confirmed: false,
                });
            }
            ack(&mut refs, 50);
            assert!(refs.repair(first, 60, 0));
            let (wire, refresh) = refs.next();
            assert_eq!(wire, 61);
            assert_eq!(refresh.unwrap().token, 50);
            refs.record(false, Some(61), refresh.and_then(Feedback::anchor));
            ack(&mut refs, 56);
            assert!(refs.pending.is_none());
            for _ in 62..=64 {
                refs.record(false, None, None);
            }
            // No new acknowledgement, including when the repair was lost.
            for lost in [62, 61] {
                assert!(refs.repair(lost, 64, 0));
                assert_eq!(refs.pending.unwrap().token, 50);
            }
            refs.record(true, None, None);
            assert!(!refs.repair(64, 65, 0));
        }
    }

    #[test]
    fn a_token_on_every_picture_still_asks_for_only_one_ack_in_ten() {
        let mut refs = References::default();
        for n in 1..=160 {
            assert_eq!(refs.record(n == 1, Some(n), None), n % 10 == 1);
        }
        assert_eq!(refs.marks.front().unwrap().wire, 1);
        assert_eq!(refs.marks.len(), 16);
    }

    #[test]
    fn restarting_at_zero_keeps_the_packetizers_numbers() {
        for mut refs in [
            References::starting_at(0),
            References::starting_at(u32::MAX.into()),
        ] {
            if refs.sent != u32::MAX {
                refs.record(false, Some(99), None);
                ack(&mut refs, u32::MAX.into());
            }
            assert_eq!(refs.next(), (0, None));
            refs.record(false, Some(200), None);
            assert_eq!(refs.next(), (1, None));
            refs.record(false, Some(201), None);
            ack(&mut refs, 1);
            let (wire, ordinary) = refs.next();
            assert_eq!(wire, 2);
            assert_eq!(ordinary.unwrap().token, 201);
            assert_eq!(ordinary.unwrap().first_lost, None);
            refs.record(false, None, None);
            assert!(refs.repair(2, 2, 0));
            assert_eq!(refs.pending.unwrap().token, 201);
        }
    }

    #[test]
    fn a_repair_must_still_be_in_picture_order_after_queued_work() {
        let mut refs = References::default();
        refs.record(true, Some(33), None);
        ack(&mut refs, 1);
        for _ in 1..butterpollo_media_policy::bitstream::ORDER_WINDOW {
            refs.record(false, None, None);
        }
        assert!(refs.repair(2, 3, 0));
        assert!(!refs.repair(2, 3, 1));
    }
}
