//! Publish foreground pressure independently of the file connection's ACKs.
//! A missing picture or sound report never closes the file window.
use super::Output;
use rubylight_native::file::pace::Pressure;
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Signal {
    until: AtomicU64,
    picture: AtomicU64,
}
impl Signal {
    pub fn start(&self) {
        self.until.store(1, Relaxed);
        self.picture.store(0, Relaxed);
    }
    pub fn end(&self) {
        self.until.store(0, Relaxed);
    }
    pub fn delay(&self, now: u64) {
        if self.until.load(Relaxed) != 0 {
            self.until.fetch_max(now + 100_000, Relaxed);
        }
    }
    fn pressure(&self, now: u64) -> Pressure {
        match self.until.load(Relaxed) {
            0 => Pressure::Idle,
            u64::MAX => Pressure::Hold,
            n if n > now => Pressure::Busy,
            _ => Pressure::Playing,
        }
    }
}
impl Output {
    pub fn picture(&self, period: Duration) {
        let now = self.now();
        let last = self.files.picture.swap(now, Relaxed);
        // Give the first pictures after a capture pause room to return.
        if last != 0 && now.saturating_sub(last) > (period.as_micros() as u64 * 4).max(150_000) {
            self.files.delay(now);
        }
    }
    pub fn pressure(&self) -> Pressure {
        self.files.pressure(self.now())
    }
    #[cfg(test)]
    pub(in crate::media) fn close_file_window(&self, closed: bool) {
        self.files
            .until
            .store(if closed { u64::MAX } else { 1 }, Relaxed);
    }
}

#[test]
fn no_report_needed_for_mic_only_muted_or_paused_streams() {
    let s = Signal::default();
    s.start();
    assert_eq!(s.pressure(30_000_000), Pressure::Playing);
    s.delay(30_000_001);
    assert_eq!(s.pressure(30_000_002), Pressure::Busy);
    assert_eq!(s.pressure(30_200_000), Pressure::Playing);
    s.end();
    assert_eq!(s.pressure(30_200_001), Pressure::Idle);
}
