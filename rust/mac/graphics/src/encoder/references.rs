//! Map VideoToolbox's opaque long-term reference tokens to the pictures a client confirmed.

use butterpollo_media_policy::ltr::{Counter, Repair};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct References {
    sent: u64,
    marks: VecDeque<(u64, i64)>,
    pub pending: Option<i64>,
}

impl References {
    pub fn starting_at(next: u64) -> Self {
        Self {
            sent: next - 1,
            ..Self::default()
        }
    }

    /// Only the final encode goes on the wire. An omission or an attempt that
    /// exceeded the cap gets neither a number nor a place in the history.
    pub fn record(&mut self, keyframe: bool, token: Option<i64>) {
        self.sent += 1;
        if keyframe {
            self.marks.clear();
            self.pending = None;
        }
        if let Some(token) = token {
            // The host keeps the last 16 confirmations between repairs.
            if self.marks.len() == 16 {
                self.marks.pop_front();
            }
            self.marks.push_back((self.sent, token));
        }
    }

    /// The first loss starts acknowledgements. Until one arrives the host
    /// still asks for an IDR. Never infer receipt from a token alone.
    pub fn repair(&mut self, first: u64, last: u64, repair: &Repair, queued: usize) -> bool {
        self.pending = None;
        if !repair.engaged || first == 0 || first > last || last > self.sent {
            return false;
        }
        // The Mac's HEVC headers carry 11 order bits. Stay within the host's
        // smaller, eight-bit window even if the previous repair was lost.
        let next = self.sent + queued as u64 + 1;
        self.pending = self
            .marks
            .iter()
            .rev()
            .find(|(wire, _)| {
                *wire < first
                    && Counter::PictureOrder.follows(*wire, next)
                    && repair.confirmed.contains(wire)
            })
            .map(|&(_, token)| token);
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_confirmed_picture_before_the_gap_can_repair_it() {
        let mut refs = References::starting_at(101);
        refs.record(true, Some(0));
        refs.record(false, Some(47));
        refs.record(false, None);
        refs.record(false, Some(53));
        let mut ack = Repair {
            engaged: true,
            confirmed: vec![100, 103, 104],
        };
        assert!(!refs.repair(103, 104, &ack, 0));
        ack.confirmed.extend([101, 102]);
        assert!(refs.repair(103, 104, &ack, 0));
        assert_eq!(refs.pending, Some(47));
        assert!(!refs.repair(104, 103, &ack, 0));
        assert_eq!(refs.pending, None);
        assert!(refs.repair(102, 104, &ack, 0));
        assert_eq!(refs.pending, Some(0));
        refs.record(true, None);
        assert_eq!(refs.pending, None);
        assert!(!refs.repair(104, 105, &ack, 0));
    }

    #[test]
    fn a_repair_must_still_be_in_picture_order_after_queued_work() {
        let mut refs = References::default();
        refs.record(true, Some(33));
        let ack = Repair {
            engaged: true,
            confirmed: vec![1],
        };
        for _ in 1..butterpollo_media_policy::bitstream::ORDER_WINDOW {
            refs.record(false, None);
        }
        assert!(refs.repair(2, 3, &ack, 0));
        assert!(!refs.repair(2, 3, &ack, 1));
    }
}
