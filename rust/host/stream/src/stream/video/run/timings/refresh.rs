//! How often the source presents a whole number of display refreshes apart.
//! Capture timestamps alone cannot tell who set the pace.

use std::time::Instant;

#[derive(Default)]
pub(super) struct Refresh {
    last: Option<(Instant, u32)>,
    intervals: u64,
    aligned: u64,
    steps: Option<u32>,
    changes: u64,
}

impl Refresh {
    pub(super) fn observe(&mut self, at: Instant, hz: Option<u32>) {
        let Some(hz) = hz.filter(|&hz| hz > 1) else {
            self.last = None;
            return;
        };
        let Some((last, previous)) = self.last.replace((at, hz)) else {
            return;
        };
        let gap = at.saturating_duration_since(last);
        if previous != hz || gap.is_zero() || gap.as_millis() >= 100 {
            return;
        }
        let periods = gap.as_secs_f64() * f64::from(hz);
        let nearest = periods.round();
        self.intervals += 1;
        if nearest >= 1. && (periods - nearest).abs() <= 0.1 {
            self.aligned += 1;
            let steps = nearest as u32;
            self.changes += u64::from(self.steps.replace(steps).is_some_and(|was| was != steps));
        }
    }

    fn verdict(&self) -> (&'static str, &'static str) {
        let n = self.intervals;
        if n < 60 {
            return ("unknown", "low");
        }
        // A steady 60 fps on 480 Hz fits both explanations. Different whole
        // intervals give stronger evidence of the grid than one interval alone.
        if self.aligned * 10 >= n * 9 {
            let varied = self.changes >= n / 20;
            (
                "refresh grid",
                if varied && n >= 240 {
                    "high"
                } else {
                    "limited"
                },
            )
        } else if self.aligned * 10 <= n * 4 {
            (
                "own pace",
                if n >= 240 && self.aligned * 10 <= n * 3 {
                    "high"
                } else {
                    "limited"
                },
            )
        } else {
            ("mixed", "low")
        }
    }

    pub(super) fn report(&self) {
        let (pace, confidence) = self.verdict();
        tracing::info!(
            pace,
            confidence,
            intervals = self.intervals,
            on_grid = self.aligned,
            "source picture timing at stream end"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn measured(gaps: &[u64]) -> Refresh {
        let mut sample = Refresh::default();
        let mut at = Instant::now();
        sample.observe(at, Some(480));
        for gap in gaps.iter().cycle().take(300) {
            at += Duration::from_micros(*gap);
            sample.observe(at, Some(480));
        }
        sample
    }

    #[test]
    fn one_interval_alone_fits_both_clocks() {
        assert_eq!(measured(&[16_667]).verdict(), ("refresh grid", "limited"));
        assert_eq!(
            measured(&[14_600, 16_667, 18_740]).verdict(),
            ("refresh grid", "high")
        );
        assert_eq!(measured(&[15_900, 17_300]).verdict(), ("own pace", "high"));
        assert_eq!(measured(&[16_667, 17_300]).verdict(), ("mixed", "low"));
    }

    #[test]
    fn no_interval_across_a_pause_or_a_mode_change() {
        let mut sample = Refresh::default();
        let mut at = Instant::now();
        for (ms, hz) in [
            (0, Some(60)),
            (17, None),
            (17, Some(60)),
            (8, Some(120)),
            (500, Some(120)),
            (0, Some(120)),
        ] {
            at += Duration::from_millis(ms);
            sample.observe(at, hz);
        }
        assert_eq!(sample.intervals, 0);
        assert_eq!(sample.verdict(), ("unknown", "low"));
    }
}
