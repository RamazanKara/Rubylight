//! Tells the text field watcher where a device tapped: the focused field may be elsewhere than
//! the device last heard (Rubylight#338).

use super::*;

impl Injector {
    /// The left button of a pass, once Windows has the pass: a click is where the pointer is then.
    pub(super) fn tell_clicks(&mut self) {
        if self.pending.clicks.is_empty() {
            return;
        }
        let mut at = POINT::default();
        // SAFETY: writes the pointer's place into a live local.
        let known = unsafe { GetCursorPos(&mut at) }.is_ok();
        for i in 0..self.pending.clicks.len() {
            if known {
                self.tell_tap([at.x, at.y], self.pending.clicks[i]);
            } else {
                self.tap.cancel();
            }
        }
        self.pending.clicks.clear();
    }

    /// A finger or the pen came down (1), was lifted (2) or was taken back, at `at` as it was
    /// injected: from the virtual screen's corner. Two fingers never tap a field.
    pub(super) fn tell_contact(&mut self, event: u8, at: POINT, alone: bool) {
        if !alone || !matches!(event, 1 | 2) {
            self.tap.cancel();
            return;
        }
        let corner = self.virtual_screen.unwrap_or_default();
        self.tell_tap([at.x + corner.left, at.y + corner.top], event == 1);
    }

    fn tell_tap(&mut self, at: [i32; 2], down: bool) {
        let now = Instant::now();
        if down {
            self.tap.down(at, now);
            return;
        }
        let height = self.rect.map_or(0, |rect| rect.bottom - rect.top);
        if self.tap.up(at, now, height) {
            (self.tapped)(at);
        }
    }
}
