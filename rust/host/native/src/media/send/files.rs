//! Each bulk connection still obeys Cubic. The media path admits only
//! measured spare capacity and only in gaps between picture batches.
use super::{Class, Duration, Ordering, Output};
use crate::media::window::Window;
use rubylight_wire::native_budget::{Budget, Path};

const FIRST: u64 = 5_000_000;
const RESET_US: u64 = 6_000;
const PAYLOAD: u64 = 1100;
const OVERHEAD: u64 = 100;
const REPORT: u64 = rubylight_native::wire::feedback::INTERVAL_US;

#[derive(Default)]
pub(in crate::media) struct Rate {
    touched: Option<u64>,
    delivered: u64,
    delay: u64,
    sampled_at: u64,
    limited_until: u64,
    queued: u64,
    queued_at: u64,
    probe: u64,
    picture: Option<u64>,
    deadline: u64,
    #[cfg(test)]
    pub(crate) closed: bool,
    #[cfg(test)]
    pub(crate) high: bool,
}

impl Rate {
    // The usual congestion controller estimates a bottleneck only when the
    // path stretches a train. On a quiet LAN there may be no such sample.
    // Probe gently on a fresh matched report, then grow only from clean
    // deliveries. Silence or a high initial path estimate earns no increase.
    pub(in crate::media) fn feedback(&mut self, now: u64, budget: &mut Budget, mut path: Path) {
        #[cfg(test)]
        if self.high {
            path.measured_bps = 1_000_000_000;
        }
        let mut earned = 0;
        if self
            .touched
            .is_some_and(|t| now.saturating_sub(t) < 3 * REPORT)
        {
            let interval = now.saturating_sub(self.sampled_at).max(REPORT / 2);
            let delivered = std::mem::take(&mut self.delivered) * 8_000_000 / interval;
            let delay = std::mem::take(&mut self.delay);
            // Stop on a large step. Near the knee use a smaller cut
            // and slow growth, then probe again after 12 clean reports.
            if delay > 0 || path.growing {
                if delay > RESET_US {
                    self.probe = FIRST;
                    self.limited_until = 0;
                } else {
                    let cut = if self.limited_until == 0 { 4 } else { 8 };
                    self.probe = (self.probe - self.probe / cut).max(FIRST);
                    self.limited_until = now + 12 * REPORT;
                }
            } else if delivered > 0 {
                let step = if self.limited_until == 0 {
                    2
                } else if now >= self.limited_until {
                    8
                } else {
                    96
                };
                self.probe = (self.probe + delivered.min(self.probe) / step).min(1_000_000_000);
            }
            earned = self.probe;
            let measured = budget.air(now).used_bps.saturating_add(earned);
            // The media estimate comes from short, spaced picture trains.
            // A clean file delivery can already exceed that older estimate.
            path.measured_bps = if path.measured_bps == 0 || delivered > 0 {
                measured
            } else {
                path.measured_bps.min(measured)
            };
            #[cfg(test)]
            {
                path.standing |= self.closed;
            }
        }
        self.sampled_at = now;
        budget.feedback_with_bulk(now, path, earned);
    }

    // Only the sending socket also reports the bytes already admitted by
    // file_turn. Count header overage, retries and control traffic once.
    pub(super) fn unpaid(&mut self, now: u64, bytes: u64) -> u64 {
        if now.saturating_sub(self.queued_at) >= REPORT {
            self.queued = 0;
        }
        let paid = self.queued.min(bytes);
        self.queued -= paid;
        bytes - paid
    }
}

impl Output {
    pub fn picture(&self, period: Duration) {
        let now = self.now();
        let mut order = self.order.lock().unwrap();
        let quiet = order
            .files
            .picture
            .is_none_or(|t| now.saturating_sub(t) > 3 * REPORT);
        if quiet && order.files.touched.is_some() {
            order.files.probe = FIRST;
            order.files.limited_until = 0;
            order.files.delivered = 0;
            order.budget.bulk_delayed(now);
        }
        order.files.picture = Some(now);
        order.files.deadline = now + period.as_micros() as u64;
    }

    pub fn file_turn(
        &self,
        window: &Window,
        limit: usize,
        same_socket: bool,
    ) -> Result<usize, Duration> {
        let mut order = self.order.lock().unwrap();
        if !order.playing || order.stopped {
            window.clear();
            return Ok(limit);
        }
        let now = self.now();
        self.charge_quic(&mut order);
        let (delivered, delay) = window.sample();
        if order
            .files
            .touched
            .is_none_or(|t| now.saturating_sub(t) >= 3 * REPORT)
        {
            order.files.probe = FIRST;
            order.files.delivered = 0;
            order.files.limited_until = 0;
            order.budget.bulk_delayed(now);
        } else {
            order.files.delivered += delivered;
        }
        order.files.touched = Some(now);
        if delay > 0 {
            order.files.delay = order.files.delay.max(delay);
            if delay > RESET_US {
                order.budget.bulk_delayed(now);
            } else {
                // Yield one measured queue drain. Losing a whole report
                // for a 3 ms queue starves a file even on a clear path.
                order.budget.pause_bulk_until(now + delay);
            }
        }
        order.files.unpaid(now, 0);
        let room = window.file_room(&order.budget, now, order.files.queued);
        if room == 0 {
            return Err(Duration::from_millis(2));
        }
        let soon = Duration::from_micros(if order.files.probe >= 100_000_000 {
            80
        } else {
            250
        });
        if self
            .heads
            .iter()
            .any(|head| head.load(Ordering::SeqCst) != 0)
        {
            return Err(soon);
        }
        let deadline = order.files.deadline;
        let grant = order
            .budget
            .grant(now, deadline, [Class::File])
            .ok_or(soon)?;
        // Leave space for TLS, QUIC and IP even in the final, short packet.
        // Limit a turn to one millisecond at the *earned* file rate.
        let wire = grant
            .bytes
            .min(room)
            .min(grant.packets as u64 * (PAYLOAD + OVERHEAD))
            .min((order.files.probe / 8000).max(PAYLOAD + OVERHEAD));
        let n =
            (limit as u64).min(wire.saturating_sub(wire.div_ceil(PAYLOAD + OVERHEAD) * OVERHEAD));
        if n == 0 {
            return Err(soon);
        }
        let mut left = n;
        while left > 0 {
            let part = left.min(PAYLOAD);
            order
                .budget
                .quic_sent(now, Class::File, (part + OVERHEAD) as u32);
            left -= part;
        }
        if same_socket {
            order.files.queued += n;
            order.files.queued_at = now;
        }
        Ok(n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_wire::native_budget::Flight;

    #[test]
    fn bulk_reservations_debit_one_payload_and_expire_if_abandoned() {
        let mut files = Rate {
            queued_at: 4,
            queued: 5000,
            ..Default::default()
        };
        assert_eq!(files.unpaid(5, 1200), 0);
        assert_eq!(files.unpaid(6, 4300), 500);
        assert_eq!(files.unpaid(7, 1200), 1200);
        files.queued = 5000;
        assert_eq!(files.unpaid(REPORT + 4, 600), 600);
        assert_eq!(files.queued, 0);
    }

    #[test]
    fn bulk_earns_more_only_on_delivery_and_yields_on_delay() {
        let mut files = Rate {
            touched: Some(0),
            probe: FIRST,
            ..Default::default()
        };
        let mut budget = Budget::default();
        for interval in 1..=4 {
            let at = interval * REPORT;
            files.touched = Some(at);
            files.feedback(at, &mut budget, Path::default());
            assert_eq!(files.probe, FIRST);
        }
        files.delivered = 40_000;
        files.feedback(
            5 * REPORT,
            &mut budget,
            Path {
                measured_bps: 2_000_000,
                ..Default::default()
            },
        );
        assert!(budget.air(5 * REPORT).speed_bps > 2_000_000);
        assert!(files.probe > FIRST);
        files.delay = 7000;
        files.feedback(6 * REPORT, &mut budget, Path::default());
        assert_eq!(files.probe, FIRST);
        assert_eq!(
            budget
                .window(9 * REPORT, Class::File, Flight::default())
                .writable,
            0
        );
    }
}
