//! Each bulk connection still obeys Cubic. The media path admits only
//! measured spare capacity and only in gaps between picture batches.
use super::{Class, Duration, Ordering, Output};
use crate::media::window::Window;
use rubylight_wire::native_budget::{Budget, Path};

const FIRST: u64 = 1_000_000;
const PAYLOAD: u64 = 1100;
const OVERHEAD: u64 = 100;
const REPORT: u64 = rubylight_native::wire::feedback::INTERVAL_US;

#[derive(Default)]
pub(in crate::media) struct Rate {
    touched: Option<u64>,
    delivered: u64,
    delayed: bool,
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
        if self
            .touched
            .is_some_and(|t| now.saturating_sub(t) < 3 * REPORT)
        {
            let delivered = std::mem::take(&mut self.delivered);
            if std::mem::take(&mut self.delayed) || path.growing {
                path.standing = true;
                self.probe = FIRST;
            } else if delivered > 0 {
                let increase = (delivered * 8_000_000 / REPORT / 4).min(self.probe / 4);
                self.probe = self.probe.saturating_add(increase).min(1_000_000_000);
            }
            // The one-datagram probe fits inside an existing valid report.
            // Count foreground demand separately from the clean file rate.
            let measured = budget.air(now).used_bps.saturating_add(self.probe);
            path.measured_bps = if path.measured_bps == 0 {
                measured
            } else {
                path.measured_bps.min(measured)
            };
            #[cfg(test)]
            {
                path.standing |= self.closed;
            }
        }
        budget.feedback(now, path);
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
            order.budget.bulk_delayed(now);
        }
        order.files.picture = Some(now);
        order.files.deadline = now + period.as_micros() as u64;
    }

    pub fn file_turn(&self, window: &Window, limit: usize) -> Result<usize, Duration> {
        let mut order = self.order.lock().unwrap();
        if !order.playing || order.stopped {
            window.clear();
            return Ok(limit);
        }
        let now = self.now();
        let (delivered, delayed) = window.sample();
        if order
            .files
            .touched
            .is_none_or(|t| now.saturating_sub(t) >= 3 * REPORT)
        {
            order.files.probe = FIRST;
            order.files.delivered = 0;
            order.budget.bulk_delayed(now);
        } else {
            order.files.delivered += delivered;
        }
        order.files.touched = Some(now);
        if delayed {
            order.files.delayed = true;
            order.budget.bulk_delayed(now);
        }
        let room = window.file_room(&order.budget, now);
        if room == 0 {
            return Err(Duration::from_millis(2));
        }
        let soon = Duration::from_micros(300);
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
        Ok(n as usize)
    }
}
