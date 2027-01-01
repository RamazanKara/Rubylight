//! Join wide native packet numbers to the existing delay and rate controller.
use butterpollo_media_policy::congestion::{self, ClientClock, Congestion, PacketResult, Usage};
use rubylight_native::wire::feedback::{Feedback, INTERVAL_US, MAX_ENTRIES, NOT_RECEIVED, TICK_US};
use rubylight_wire::native_budget::{Budget, Class, Path};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Reports {
    controller: Option<Congestion>,
    clock: ClientClock,
    last: Option<(u32, u64)>,
    rtt: Duration,
    variation: Duration,
    pub sound_loss_until: u64,
    pub overusing: bool,
}

impl Reports {
    pub fn new(kbps: u32, period: Duration) -> Self {
        let max = u64::from(kbps).max(1) * 1000;
        let mut controller = Congestion::new(max.min(1_000_000), max);
        controller.set_frame_period(period);
        Self {
            controller: Some(controller),
            ..Default::default()
        }
    }

    pub fn set_bitrate(&mut self, kbps: u32) {
        let max = u64::from(kbps).max(1) * 1000;
        if let Some(c) = &mut self.controller {
            c.set_bounds(max.min(1_000_000), max);
        }
    }

    #[cfg(test)]
    pub fn max_bps(&self) -> Option<u64> {
        self.controller.as_ref().map(Congestion::max_bps)
    }

    pub fn pace(&self, requested: u64) -> u64 {
        let Some(c) = &self.controller else {
            return requested;
        };
        if c.target_bps() < c.max_bps() {
            return requested.min(
                c.bottleneck_bps()
                    .unwrap_or(requested)
                    .max(c.target_bps() * 5 / 4),
            );
        }
        requested
    }

    pub fn retry_delay(&self) -> Duration {
        self.rtt + 2 * self.variation + Duration::from_millis(1)
    }

    pub fn apply(
        &mut self,
        budget: &mut Budget,

        report: &Feedback,
        now: u64,
        rtt: Duration,
    ) -> bool {
        let Some(c) = &mut self.controller else {
            return false;
        };
        if self
            .last
            .is_some_and(|(id, _)| report.report.wrapping_sub(id) as i32 <= 0)
        {
            return false;
        }
        let mut packets = [PacketResult::default(); MAX_ENTRIES];
        let mut count = 0;
        let mut base = None;
        let mut last = self.last.map(|(_, seq)| seq);
        for (i, &tick) in report.entries.iter().enumerate() {
            let seq = report.base + i as u64 * u64::from(report.stride);
            if last.is_some_and(|s| seq <= s) {
                continue;
            }
            let Some(sent) = budget.lookup(seq) else {
                continue;
            };
            if tick == NOT_RECEIVED && sent.class == Class::Sound {
                self.sound_loss_until = now.saturating_add(INTERVAL_US);
            }
            let t = *base.get_or_insert_with(|| self.clock.unwrap(report.base_arrival_us));
            packets[count] = PacketResult {
                sent_us: sent.at_us,
                arrival_us: (tick != NOT_RECEIVED).then_some(t + u64::from(tick) * TICK_US),
                wire_bytes: sent.bytes,
            };
            last = Some(seq);
            count += 1;
        }
        if count == 0 {
            return false;
        }
        self.variation = if self.rtt.is_zero() {
            rtt / 2
        } else {
            (3 * self.variation + self.rtt.abs_diff(rtt)) / 4
        };
        self.rtt = rtt;
        self.last = Some((report.report, last.unwrap()));
        c.on_feedback(
            now,
            congestion::Feedback {
                packets: &packets[..count],
                stride: report.stride,
                late: report.late,
                skipped: 0,
            },
            report.encoded_len(),
        );
        self.overusing = c.usage() == Usage::Overusing;
        budget.feedback(
            now,
            Path {
                rtt_us: rtt.as_micros() as u64,
                // acked_bps is total media over a sliding interval, not the
                // serialization rate of a packet train. Feeding it back as
                // capacity makes even a quiet LAN look completely full.
                delivery_bps: 0,
                measured_bps: c.bottleneck_bps().unwrap_or_default(),
                growing: self.overusing,
                ..Default::default()
            },
        );
        true
    }
}
