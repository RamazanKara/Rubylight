//! Split the connection's requested bitrate before setting up each track.
//! Each share goes through the usual [picture controller](crate::picture_control::PictureControl)
//! and [pacer](crate::network_pacing::Pacer). Submit only due batches to the
//! connection's [send order](rubylight_wire::native_budget::Budget).

use std::collections::BTreeMap;

#[derive(Default)]
pub struct Pictures {
    weights: BTreeMap<u16, u32>,
}

impl Pictures {
    /// A zero weight ends this track. Remaining tracks recover its share immediately.
    pub fn weight(&mut self, track: u16, weight: u32) {
        if weight == 0 {
            self.weights.remove(&track);
        } else {
            self.weights.insert(track, weight);
        }
    }

    /// Round down so the sum of the requests never exceeds the connection rate.
    pub fn kbps(&self, track: u16, requested_kbps: u32) -> u32 {
        let Some(&weight) = self.weights.get(&track) else {
            return 0;
        };
        let sum: u64 = self.weights.values().copied().map(u64::from).sum();
        (u64::from(requested_kbps) * u64::from(weight) / sum) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_shares_follow_track_lifetime() {
        let mut p = Pictures::default();
        p.weight(5, 1);
        p.weight(7, 3);
        assert_eq!((p.kbps(5, 40_000), p.kbps(7, 40_000)), (10_000, 30_000));
        p.weight(7, 0);
        assert_eq!((p.kbps(5, 40_000), p.kbps(7, 40_000)), (40_000, 0));
        p.weight(5, 0);
        assert_eq!(p.kbps(5, 40_000), 0);
    }

    #[test]
    fn shares_never_overcommit_even_at_the_largest_weights() {
        let mut p = Pictures::default();
        for id in 0..4 {
            p.weight(id, u32::MAX - u32::from(id));
        }
        let total: u64 = (0..4).map(|id| u64::from(p.kbps(id, u32::MAX))).sum();
        assert!((u64::from(u32::MAX) - 3..=u64::from(u32::MAX)).contains(&total));
    }
}
