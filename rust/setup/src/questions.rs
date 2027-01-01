//! What the setup window asks: one page, whose first button installs. The optional pages come only
//! with a button of their own, because whoever installs Rubylight for the first time cannot answer
//! them, and the web console offers the same where it matters.
use crate::install::Activity;

pub const CHANGE_FOLDER: &str = "Change folder…";
/// The button that opens the optional pages.
pub const OPTIONS: &str = "Options…";

/// The optional page for the virtual gamepad driver: heading, text and checkbox.
pub const GAMEPAD: [&str; 3] = [
    "Controllers in games",
    "Rubylight’s virtual gamepad driver makes the controllers of your devices work in games on this PC. Without it, only mouse, keyboard and touch do.",
    "Install the virtual gamepad driver for controllers",
];

/// The optional pages; by default none is asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pages {
    pub gamepad: bool,
    pub usbip: bool,
    pub wake: bool,
}
impl Pages {
    /// Every page the command line did not answer.
    pub fn all(no_gamepad: bool, usbip: Option<bool>, wake: Option<bool>) -> Self {
        Self {
            gamepad: !no_gamepad,
            usbip: usbip.is_none(),
            wake: wake.is_none(),
        }
    }
}

/// The first page's other buttons: a new installation chooses its folder, and what the command
/// line did not answer opens with [`OPTIONS`].
pub fn others(choosable: bool, every_page: Pages) -> Vec<&'static str> {
    [
        (choosable, CHANGE_FOLDER),
        (every_page != Pages::default(), OPTIONS),
    ]
    .into_iter()
    .filter_map(|(shown, label)| shown.then_some(label))
    .collect()
}

/// The first page's heading and the button that starts the work.
pub fn heading(updating: bool) -> String {
    if updating {
        format!("Update Rubylight to {}", env!("CARGO_PKG_VERSION"))
    } else {
        format!("Install Rubylight {}", env!("CARGO_PKG_VERSION"))
    }
}
pub fn start(updating: bool) -> &'static str {
    if updating {
        "Update Rubylight"
    } else {
        "Install Rubylight"
    }
}

/// What happens to streams and open games. `updating`: only Rubylight's own service stops. `previous_host`:
/// setup stops a host, which can't always say whether it streams.
pub fn streams(activity: Activity, updating: bool, previous_host: bool) -> Option<&'static str> {
    if activity == Activity::Open {
        Some(
            "No device is streaming, but Rubylight reports that a game or the second desktop is still open on this PC. If so, save your work first: installing closes it. If nothing is open, go on: Rubylight 8.0 can report this by mistake.",
        )
    } else if activity == Activity::Streaming {
        Some(
            "Rubylight is streaming. Installing ends the stream and closes games started from Moonlight; connect again when setup has finished.",
        )
    } else if updating {
        Some(
            "Rubylight restarts during the update. A stream that starts meanwhile ends; connect again when setup has finished.",
        )
    } else if previous_host {
        Some(
            "A streaming host is already installed on this PC. Setup stops it, so any stream it is serving ends and games started from it close; connect again when setup has finished.",
        )
    } else {
        None
    }
}

/// What to ask right before installing when something else is open than on the first page.
pub fn started_meanwhile(before: Activity, now: Activity) -> Option<&'static str> {
    (now != before)
        .then(|| streams(now, false, false))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_page_installs_and_the_optional_ones_wait_behind_a_button() {
        // Not a page more for whoever does not ask for one, first installation or update.
        let none = Pages::default();
        assert!(!none.gamepad && !none.usbip && !none.wake);
        let all = Pages::all(false, None, None);
        assert!(all.gamepad && all.usbip && all.wake);
        assert_eq!(others(true, all), ["Change folder…", "Options…"]);
        // An installation in place has no folder to change.
        assert_eq!(others(false, all), ["Options…"]);
        // What the command line answered is not asked, and with all of it answered nothing is.
        let explicit = Pages::all(false, Some(true), None);
        assert!(!explicit.usbip && explicit.wake);
        assert_eq!(
            others(true, Pages::all(true, Some(false), Some(true))),
            ["Change folder…"]
        );
    }

    #[test]
    fn an_update_speaks_of_rubylight_not_of_another_host() {
        assert!(heading(true).starts_with("Update Rubylight to "));
        assert!(heading(false).starts_with("Install Rubylight "));
        assert_eq!(start(true), "Update Rubylight");
        let update = streams(Activity::Idle, true, true).unwrap();
        assert!(update.contains("Rubylight restarts"), "{update}");
        let replaced = streams(Activity::Idle, false, true).unwrap();
        assert!(replaced.contains("Setup stops it"), "{replaced}");
        for updating in [true, false] {
            let live = streams(Activity::Streaming, updating, true).unwrap();
            assert!(live.contains("ends the stream"), "{live}");
        }
        assert_eq!(streams(Activity::Idle, false, false), None);
        // Nobody streams: that is not what the window says, but that work may be lost.
        let open = streams(Activity::Open, true, true).unwrap();
        assert!(open.contains("save your work first") && !open.contains("ends the stream"));
    }

    #[test]
    fn a_game_opened_while_setup_asks_is_named_before_it_is_closed() {
        use Activity::{Idle, Open, Streaming};
        for before in [Idle, Streaming] {
            let text = started_meanwhile(before, Open).unwrap();
            assert!(text.contains("save your work first"));
        }
        for before in [Idle, Open] {
            let text = started_meanwhile(before, Streaming).unwrap();
            assert!(text.contains("closes games"));
        }
        // The first page has said it, or there is nothing left to end.
        for before in [Idle, Streaming, Open] {
            assert_eq!(started_meanwhile(before, before), None);
            assert_eq!(started_meanwhile(before, Idle), None);
        }
    }
}
