//! A desktop stream whose window lands on another screen: a monitor was unplugged or plugged in, or
//! the player moved the stream there. The PC can change the running picture's size, but the virtual
//! display it made keeps its size, its refresh rate and its Windows scale. Connecting again gives the
//! new screen a display of its own. iPhone and iPad have `monitor_output`, Android `GameVideoOutput`.

/// How long the stream has to fill a screen of one size before it connects again: a monitor that
/// wakes, changes its input or trains its link leaves for a moment and comes back.
pub const SETTLE_MS: u64 = 2_000;

/// No reconnect earlier than this after the stream's start, so a monitor that comes and goes does not
/// keep the stream connecting.
pub const RECONNECT_AFTER_MS: u64 = crate::monitor_output::RECONNECT_AFTER_MS;

/// A stream without a picture for this long may have lost its PC, as when the computer wakes from
/// sleep: a reconnect then only fails, and the stream's own recovery is on its way.
pub const ALIVE_MS: u64 = 1_000;

/// Whether a Rubylight of this version keeps a game that quits when everyone leaves while its device
/// connects again over the stream it still has open: 8.0.2 and later. With an earlier one, or a host
/// that gives no version, a reconnect nobody asked for could close the game.
pub fn keeps_the_game(host_version: Option<&str>) -> bool {
    let Some(version) = host_version else {
        return false;
    };
    let mut parts = version
        .trim()
        .split(['.', '-', '+'])
        .map_while(|part| part.parse::<u32>().ok());
    let mut next = || parts.next();
    let (Some(major), Some(minor), Some(patch)) = (next(), next(), next()) else {
        return false;
    };
    (major, minor, patch) >= (8, 0, 2)
}

/// The stream when its screen changed.
#[derive(Clone, Copy, Debug)]
pub struct Stream {
    /// The size its virtual display was made for, whatever the picture's size is by now.
    pub made_for: (u32, u32),
    /// The window is on another screen than the one the stream was started for. One screen can be read at two
    /// sizes: a MacBook's with the rows beside its camera notch, and without them for a Space.
    pub other_screen: bool,
    /// It fills the screen. A window dragged to another one goes on as it is.
    pub fullscreen: bool,
    /// Nobody sees it now: the window is minimized or hidden.
    pub hidden: bool,
    /// The PC may show it on a display made for it, and keeps the game meanwhile
    /// ([`keeps_the_game`]). Not on the PC's own monitor, nor on the display of a game that another
    /// device started.
    pub own_display: bool,
    pub running_ms: u64,
    /// Since the last picture came; None before the first.
    pub still_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not yet: asked again on the next pass.
    Wait,
    /// The PC changes the running stream, if anything is to change.
    InPlace,
    /// The stream connects again to the same game.
    Reconnect,
}

/// What becomes of a stream that a screen gives the size `wanted`, `settled_ms` after that size, or
/// whether the stream fills the screen, last changed. A refresh rate alone is not worth a break of a second or more.
pub fn step(wanted: (u32, u32), settled_ms: u64, stream: Stream) -> Step {
    if wanted == stream.made_for
        || !stream.other_screen
        || !stream.fullscreen
        || !stream.own_display
    {
        return Step::InPlace;
    }
    let alive = stream.still_ms.is_some_and(|ms| ms < ALIVE_MS);
    if settled_ms < SETTLE_MS || stream.running_ms < RECONNECT_AFTER_MS || stream.hidden || !alive {
        return Step::Wait;
    }
    Step::Reconnect
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: (u32, u32) = (2560, 1440);
    const LAPTOP: (u32, u32) = (3024, 1900);
    /// Made for the monitor, and now on another screen.
    const MOVED: Stream = Stream {
        made_for: MONITOR,
        other_screen: true,
        fullscreen: true,
        hidden: false,
        own_display: true,
        running_ms: 60_000,
        still_ms: Some(7),
    };

    #[test]
    fn a_screen_that_stays_gets_a_display_of_its_own_both_ways() {
        for (made_for, wanted) in [(MONITOR, LAPTOP), (LAPTOP, MONITOR)] {
            let stream = Stream { made_for, ..MOVED };
            for settled in [0, 300, SETTLE_MS - 1] {
                assert_eq!(step(wanted, settled, stream), Step::Wait, "{settled}");
            }
            assert_eq!(step(wanted, SETTLE_MS, stream), Step::Reconnect);
        }
    }

    #[test]
    fn a_monitor_that_comes_back_or_only_changes_its_rate_never_breaks_the_stream() {
        // Plugged in again it may count as another screen, but the PC's display already fits it.
        for settled in [0, SETTLE_MS, 60_000] {
            assert_eq!(step(MONITOR, settled, MOVED), Step::InPlace);
        }
    }

    #[test]
    fn a_second_size_of_the_same_screen_does_not_reconnect() {
        // The MacBook's screen with the rows beside the notch. A reconnect would read the size
        // without them again, and so go on forever.
        let stream = Stream {
            made_for: LAPTOP,
            other_screen: false,
            ..MOVED
        };
        assert_eq!(step((3024, 1964), 60_000, stream), Step::InPlace);
    }

    #[test]
    fn only_a_pc_that_keeps_the_game_is_asked_again() {
        for version in ["8.0.2", "8.1.6", "8.1.7-rc.24", "9.0.0", "10.0.1"] {
            assert!(keeps_the_game(Some(version)), "{version}");
        }
        for version in ["8.0.1", "7.9.9", "8", "8.0", "", "unknown"] {
            assert!(!keeps_the_game(Some(version)), "{version}");
        }
        assert!(!keeps_the_game(None));
    }

    #[test]
    fn a_window_and_the_pcs_own_monitor_keep_the_connection() {
        for stream in [
            Stream {
                fullscreen: false,
                ..MOVED
            },
            Stream {
                own_display: false,
                ..MOVED
            },
        ] {
            assert_eq!(step(LAPTOP, 60_000, stream), Step::InPlace, "{stream:?}");
        }
    }

    #[test]
    fn a_young_a_hidden_and_a_silent_stream_wait() {
        for stream in [
            Stream {
                running_ms: RECONNECT_AFTER_MS - 1,
                ..MOVED
            },
            Stream {
                hidden: true,
                ..MOVED
            },
            Stream {
                still_ms: Some(ALIVE_MS),
                ..MOVED
            },
            Stream {
                still_ms: None,
                ..MOVED
            },
        ] {
            assert_eq!(step(LAPTOP, 60_000, stream), Step::Wait, "{stream:?}");
        }
    }
}
