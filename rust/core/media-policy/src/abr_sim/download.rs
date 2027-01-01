//! A long download beside the stream: TCP Cubic (RFC 9438) over the same queue, as Windows,
//! macOS and Linux run it. Integers only, one packet at a time.

use super::link::{Fate, Link};
use super::{Agenda, Event, Who};

const PACKET: u64 = 1_500;
/// Round trip to the server without the link's queue. Assumed: a server in the same country.
const PATH_US: u64 = 20_000;
/// Cubic's cut keeps seven tenths of the window.
const KEEP_PERCENT: u64 = 70;

/// What reaches the sender about one packet.
#[derive(Clone, Copy, Debug)]
pub(super) enum Heard {
    /// Acknowledged; the time it was sent.
    Arrived(u64),
    /// Found missing; its place in the download.
    Missing(u64),
}

pub(super) struct Download {
    /// Packets in flight and allowed in flight, the latter in thousandths.
    flying: u64,
    window: u64,
    slow_start: bool,
    /// The window before the last cut, when that was, and how long after it the window is back
    /// there.
    before_cut: u64,
    cut_us: u64,
    back_ms: u64,
    /// Packets sent; a loss of one sent before `cut_at` belongs to the cut already made.
    sent: u64,
    cut_at: u64,
    least_rtt_us: u64,
    pub delivered_bytes: u64,
}

/// The whole cube root of `n`.
fn cube_root(n: u64) -> u64 {
    let (mut low, mut high) = (0, 2_000_000u64);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if middle * middle * middle <= n {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

impl Download {
    pub(super) fn new() -> Self {
        Download {
            flying: 0,
            window: 10_000,
            slow_start: true,
            before_cut: 0,
            cut_us: 0,
            back_ms: 0,
            sent: 0,
            cut_at: 0,
            least_rtt_us: u64::MAX,
            delivered_bytes: 0,
        }
    }

    /// Cubic's window `since_us` after a cut, thousandths of a packet: 0.4 (t - K)³ + the window
    /// before it, with K ([`Self::back_ms`]) such that it starts from what the cut left.
    fn cubic(&self, since_us: u64) -> u64 {
        let t = (since_us / 1_000) as i64 - self.back_ms as i64;
        (self.before_cut as i64 + t * t * t / 2_500_000).max(0) as u64
    }

    fn cut(&mut self, now_us: u64) {
        // Fast convergence: a window that did not get back leaves room for others.
        self.before_cut = if self.window < self.before_cut {
            self.window * (100 + KEEP_PERCENT) / 200
        } else {
            self.window
        };
        self.window = (self.window * KEEP_PERCENT / 100).max(2_000);
        self.back_ms = cube_root(self.before_cut.saturating_sub(self.window) * 2_500_000);
        self.cut_us = now_us;
        self.cut_at = self.sent;
    }

    pub(super) fn heard(&mut self, now_us: u64, what: Heard) {
        self.flying -= 1;
        match what {
            Heard::Arrived(sent_us) => {
                self.delivered_bytes += PACKET;
                let rtt = now_us - sent_us;
                self.least_rtt_us = self.least_rtt_us.min(rtt);
                if self.slow_start {
                    self.window += 1_000;
                    // HyStart (RFC 9406): out of slow start once the queue shows.
                    let margin = (self.least_rtt_us / 8).clamp(4_000, 16_000);
                    if rtt > self.least_rtt_us + margin {
                        self.slow_start = false;
                        self.before_cut = self.window;
                        self.cut_us = now_us;
                    }
                    return;
                }
                let since = now_us - self.cut_us + self.least_rtt_us;
                // What Reno would have by now, where that is more.
                let reno = self.cubic(0) + since * 529 / rtt.max(1);
                // Until the first loss the curve would be too shy: 1 packet per 20 instead.
                let blind = if self.cut_at == 0 {
                    self.window * 21 / 20
                } else {
                    0
                };
                let target = self
                    .cubic(since)
                    .max(reno)
                    .max(blind)
                    .min(self.window * 3 / 2)
                    .max(self.window);
                self.window += (target - self.window) * 1_000 / self.window;
            }
            Heard::Missing(place) => {
                if place < self.cut_at {
                    return;
                }
                self.slow_start = false;
                self.cut(now_us);
            }
        }
    }

    /// Sends what the window allows, ten packets at most, and comes back for the rest.
    pub(super) fn send(&mut self, now_us: u64, who: Who, link: &mut Link, agenda: &mut Agenda) {
        self.send_with(now_us, who, link, agenda, None);
    }

    /// When comparing the same pictures beside different file senders,
    /// keep the file's loss draws independent of those for media.
    pub(super) fn send_with(
        &mut self,
        now_us: u64,
        who: Who,
        link: &mut Link,
        agenda: &mut Agenda,
        mut loss: Option<&mut Link>,
    ) {
        let mut burst = 0;
        while (self.flying + 1) * 1_000 <= self.window {
            if burst == 10 {
                agenda.add(now_us + 100, who, Event::Send);
                break;
            }
            burst += 1;
            self.flying += 1;
            let (due, what) = match link.offer_with(now_us, PACKET, loss.as_deref_mut()) {
                Fate::Arrived(us) => (us + PATH_US, Heard::Arrived(now_us)),
                // Later packets, which waited in the same queue, tell of the gap.
                Fate::Lost | Fate::Refused => (
                    now_us + link.queue_us(now_us) + link.base_delay_us(now_us) + PATH_US,
                    Heard::Missing(self.sent),
                ),
            };
            self.sent += 1;
            agenda.add(due, who, Event::Heard(what));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_back_where_it_was_after_k() {
        let mut d = Download::new();
        d.window = 400_000;
        d.cut(0);
        assert_eq!(d.window, 280_000);
        // K = cbrt(120 / 0.4) = 6.69 s.
        assert_eq!(d.cubic(6_694_000), 400_000);
        let start = d.cubic(0);
        assert!((279_000..=281_000).contains(&start), "{start}");
        assert!(d.cubic(10_000_000) > 410_000);
        // A second cut before it got back: the first window is given up.
        d.cut(1_000_000);
        assert_eq!((d.window, d.before_cut), (196_000, 238_000));
    }

    #[test]
    fn cube_roots_are_whole_and_rounded_down() {
        assert_eq!(
            [0, 1, 7, 8, 1_000_000_000].map(cube_root),
            [0, 1, 1, 2, 1_000]
        );
    }
}
