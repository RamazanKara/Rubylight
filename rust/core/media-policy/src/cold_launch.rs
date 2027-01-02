//! Waking the console display during a cold launch (issue #117). A launch on a
//! locked PC, or one whose display Windows switched off, gets no first frame:
//! Windows stops composing a physical display that is off, and a Rubylight
//! virtual display's IddCx path stays committed without a swap chain. The host
//! holds a display-required power request for the whole stream, and while it
//! waits for the first frame it wakes the display with the net-zero mouse move
//! a client's first input makes, on the input desktop (the lock screen's when
//! the PC is locked). A launch whose first frame arrives in time never wakes
//! anything.

use std::time::{Duration, Instant};

/// How long the first-frame wait goes without a frame before each wake: the
/// first after a second, then again while the display powers up, all within
/// the wait's 10 seconds.
pub const WAKES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];

/// Whether the first-frame wait wakes the console display now, after
/// `waited` without a frame and `sent` wakes so far. `swap_chain` is the
/// virtual display's IddCx state: `Some(false)` when the path has no swap
/// chain, as when the display is off; `Some(true)` when Windows composes it,
/// which a wake cannot help; None for a physical display (or one the driver
/// does not report), which a wake can switch back on.
pub fn wake_now(waited: Duration, sent: usize, swap_chain: Option<bool>) -> bool {
    swap_chain != Some(true) && WAKES.get(sent).is_some_and(|after| waited >= *after)
}

/// The PC's screens at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreensNow {
    pub off: bool,
    pub locked: bool,
    /// How often they went off so far, so that a short time off is not missed.
    pub went_off: u64,
}

/// What [`DarkScreens::look`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screens {
    Wake,
    /// They are back on, but Windows goes on with the picture of the window only once told to.
    CameOn,
}

/// What the stream of a game's window does about the PC's screens (issue #516). While they are
/// off, Windows goes on with the pictures of a game that presents with the flip model, but draws
/// no older game's window, and goes on with it afterwards only once told to. The first-frame wait
/// above doesn't notice: a window gives one picture even then. So each time the screens go off,
/// the window is in doubt until its pictures go on; only one whose pictures stop has the screens
/// woken. On a locked PC nothing is done until it is unlocked.
#[derive(Debug, Default)]
pub struct DarkScreens {
    seen: Option<Seen>,
    /// Since when the window is in doubt, and the stream's pictures that don't count for it.
    doubt: Option<(Instant, u64)>,
    /// Since when the screens are asked for, and how often they were woken.
    asked: Option<Instant>,
    sent: usize,
}
#[derive(Debug)]
struct Seen {
    first: u64,
    pictures: u64,
    at: Instant,
    went_off: u64,
}
impl DarkScreens {
    /// How long the screens have been asked for at each wake.
    const WAKES: [Duration; 4] = [
        Duration::ZERO,
        Duration::from_secs(1),
        Duration::from_secs(3),
        Duration::from_secs(6),
    ];
    /// Screens that are still off now stay off.
    const STAY_OFF: Duration = Duration::from_secs(8);
    /// Pictures stopped after this long without one; those of a game that only starts come later.
    const STOPPED: Duration = Duration::from_millis(500);
    const STARTS: Duration = Duration::from_secs(2);
    /// A window that gives this many pictures is drawn. The first second doesn't count: pictures
    /// from before may still arrive.
    const DRAWN: u64 = 30;
    const SETTLE: Duration = Duration::from_secs(1);

    /// What to do about the `screens` now that the stream got `pictures` of its window so far.
    pub fn look(&mut self, screens: ScreensNow, pictures: u64, now: Instant) -> Option<Screens> {
        let known = self.seen.is_some();
        let seen = self.seen.get_or_insert(Seen {
            first: pictures,
            pictures,
            at: now,
            went_off: screens.went_off,
        });
        let went_off = std::mem::replace(&mut seen.went_off, screens.went_off) != screens.went_off;
        if went_off || (!known && screens.off) {
            self.doubt = Some((now, pictures));
        }
        // A game may have stood still in a menu before. And news of the count can come a look ahead
        // of the state, which must not pass for screens that came on again.
        if std::mem::replace(&mut seen.pictures, pictures) != pictures || screens.locked || went_off
        {
            seen.at = now;
        }
        if let Some((since, before)) = &mut self.doubt {
            if now.saturating_duration_since(*since) < Self::SETTLE {
                *before = pictures;
            } else if pictures.saturating_sub(*before) >= Self::DRAWN {
                self.doubt = None;
            }
        }
        if !screens.off || screens.locked || went_off {
            self.asked = None;
            self.sent = 0;
        }
        let starts = screens.off && pictures.saturating_sub(seen.first) < Self::DRAWN;
        let wait = if starts { Self::STARTS } else { Self::STOPPED };
        if self.doubt.is_none() || now.saturating_duration_since(seen.at) < wait {
            self.asked = None;
            return None;
        }
        if !screens.off {
            self.doubt = None;
            return Some(Screens::CameOn);
        }
        let asked = now.saturating_duration_since(*self.asked.get_or_insert(now));
        let due = Self::WAKES
            .get(self.sent)
            .is_some_and(|after| asked >= *after);
        self.sent += usize::from(due);
        due.then_some(Screens::Wake)
    }

    /// How many wake attempts have been requested in the current dark-screen cycle.
    pub fn wakes_sent(&self) -> usize {
        self.sent
    }

    /// Whether the screens stayed off although they were woken, and the pictures away.
    pub fn stay_off(&self, now: Instant) -> bool {
        self.asked
            .is_some_and(|asked| now.saturating_duration_since(asked) >= Self::STAY_OFF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_launch_that_gets_its_first_frame_in_time_wakes_nothing() {
        for swap_chain in [None, Some(false), Some(true)] {
            assert!(!wake_now(Duration::ZERO, 0, swap_chain));
            assert!(!wake_now(999 * MS, 0, swap_chain));
        }
    }

    #[test]
    fn a_physical_display_that_stays_dark_is_woken_too() {
        // Issue #117: before, only a virtual display without a swap chain was
        // woken, once; a locked PC's physical display never was.
        assert!(wake_now(Duration::from_secs(1), 0, None));
        assert!(wake_now(Duration::from_secs(1), 0, Some(false)));
        // A virtual display Windows composes is not off.
        assert!(!wake_now(Duration::from_secs(5), 0, Some(true)));
    }

    #[test]
    fn the_wake_repeats_while_the_display_powers_up_then_stops() {
        let display = None;
        assert!(!wake_now(2999 * MS, 1, display));
        assert!(wake_now(Duration::from_secs(3), 1, display));
        assert!(!wake_now(Duration::from_secs(5), 2, display));
        assert!(wake_now(Duration::from_secs(6), 2, display));
        // Bounded: three wakes in all, the last well before the 10 s deadline.
        assert!(!wake_now(Duration::from_secs(9), 3, display));
        assert!(WAKES.iter().all(|after| *after < Duration::from_secs(10)));
        // Each one once: a sent wake waits for the next step.
        let mut sent = 0;
        for tenth in 0..100 {
            if wake_now(Duration::from_millis(tenth * 100), sent, Some(false)) {
                sent += 1;
            }
        }
        assert_eq!(sent, WAKES.len());
    }

    /// A stream that looks every 100 ms, as the host's does.
    struct Stream {
        dark: DarkScreens,
        screens: ScreensNow,
        pictures: u64,
        now: Instant,
    }
    impl Stream {
        /// One whose game has run for a while.
        fn running() -> Self {
            let mut stream = Self {
                dark: DarkScreens::default(),
                screens: ScreensNow::default(),
                pictures: 0,
                now: Instant::now(),
            };
            assert_eq!(stream.run(50, 6), []);
            stream
        }
        fn off(&mut self) {
            self.screens.off = true;
            self.screens.went_off += 1;
        }
        /// What was asked for in so many looks, and at which, with so many pictures in each.
        fn run(&mut self, looks: u32, pictures: u64) -> Vec<(u32, Screens)> {
            (0..looks)
                .filter_map(|look| {
                    self.now += 100 * MS;
                    self.pictures += pictures;
                    let asked = self.dark.look(self.screens, self.pictures, self.now);
                    asked.map(|asked| (look, asked))
                })
                .collect()
        }
        fn said(&self) -> bool {
            self.dark.stay_off(self.now)
        }
    }

    #[test]
    fn screens_are_woken_half_a_second_after_the_pictures_stop_then_it_is_said() {
        let mut older = Stream::running();
        older.off();
        let wakes = [5, 15, 35, 65].map(|look| (look, Screens::Wake));
        assert_eq!(older.run(85, 0), wakes);
        assert!(!older.said());
        assert_eq!(older.run(1, 0), []);
        assert!(older.said());
        // Somebody turns them on: drawn again at once, and once.
        older.screens.off = false;
        assert_eq!(older.run(30, 0), [(0, Screens::CameOn)]);
        assert!(!older.said());
        // The next time as the first.
        assert_eq!(older.run(30, 6), []);
        older.off();
        assert_eq!(older.run(10, 0), [(5, Screens::Wake)]);
    }

    #[test]
    fn a_game_whose_pictures_go_on_in_the_dark_needs_no_screens() {
        let mut newer = Stream::running();
        // It loads with the screens on, which says nothing about the dark.
        assert_eq!(newer.run(150, 0), []);
        newer.off();
        assert_eq!(newer.run(40, 6), []);
        // Nor does it need them as it loads in the dark, now that its pictures came there.
        assert_eq!(newer.run(150, 0), []);
        assert!(!newer.said());
        newer.screens.off = false;
        assert_eq!(newer.run(50, 0), []);
    }

    #[test]
    fn a_game_that_stands_still_as_the_screens_go_off_gets_its_half_second_too() {
        let mut older = Stream::running();
        assert_eq!(older.run(50, 0), [], "a menu");
        // The count comes a look ahead of the state.
        older.screens.went_off += 1;
        assert_eq!(older.run(1, 0), []);
        older.screens.off = true;
        assert_eq!(older.run(10, 0), [(4, Screens::Wake)]);
    }

    #[test]
    fn a_notice_goes_as_soon_as_pictures_come() {
        let mut stream = Stream::running();
        stream.off();
        stream.run(100, 0);
        assert!(stream.said());
        assert_eq!(stream.run(1, 6), []);
        assert!(!stream.said());
    }

    #[test]
    fn a_game_that_starts_in_the_dark_gets_two_seconds() {
        let mut stream = Stream {
            dark: DarkScreens::default(),
            screens: ScreensNow::default(),
            pictures: 1,
            now: Instant::now(),
        };
        stream.screens.off = true;
        assert_eq!(stream.run(25, 0), [(20, Screens::Wake)]);
    }

    #[test]
    fn a_locked_pc_is_left_alone_and_the_game_is_drawn_again_once_it_is_unlocked() {
        let mut older = Stream::running();
        older.screens.locked = true;
        older.off();
        assert_eq!(older.run(200, 0), []);
        assert!(!older.said());
        older.screens.off = false;
        assert_eq!(older.run(50, 0), [], "the lock screen shows");
        older.screens.locked = false;
        assert_eq!(older.run(50, 0), [(4, Screens::CameOn)]);
        // Locked only once they are off: no notice either.
        older.run(30, 6);
        older.off();
        older.run(100, 0);
        assert!(older.said());
        older.screens.locked = true;
        assert_eq!(older.run(100, 0), []);
        assert!(!older.said());
    }

    #[test]
    fn a_time_off_between_two_looks_is_not_missed() {
        let mut older = Stream::running();
        older.screens.went_off += 1;
        assert_eq!(older.run(50, 0), [(5, Screens::CameOn)]);
        // One picture as they come on doesn't say that it is drawn.
        older.run(30, 6);
        older.screens.went_off += 1;
        older.run(1, 1);
        assert_eq!(older.run(50, 0), [(4, Screens::CameOn)]);
        // A newer game is left as it is.
        older.run(30, 6);
        older.screens.went_off += 1;
        assert_eq!(older.run(30, 6), []);
        assert_eq!(older.run(50, 0), []);
    }
}
