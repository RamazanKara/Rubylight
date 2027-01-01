//! Select the host's background game provider before replacing any stream.
//! Co-op entries always use their own helper. An unavailable provider never
//! changes this choice or turns a background game into a desktop stream.
//! [`Closed`] is the one answer to whether anything can start at all: the
//! console's switch and a launch both go by it.
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub use butterpollo_config::config::{
    BACKGROUND_MODE_KEY as KEY, retired_background_mode as retired_background,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Workstation,
    // Retain the /api/coop wire name for existing clients. The setting
    // uses a distinct value to distinguish it from past automatic writes.
    Nucleus,
}

pub const INVALID: &str =
    "Choose Second desktop or Co-op helper in Settings › Games › Play together › Background game mode.";

pub fn parse(text: &str) -> Result<Mode, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "" | "workstation" => Ok(Mode::Workstation),
        "coop_helper" => Ok(Mode::Nucleus),
        // Also cover a configuration read before migration.
        other if retired_background(other) => Ok(Mode::Workstation),
        other => Err(format!("{KEY} = {other} is not a mode. {INVALID}")),
    }
}

/// What this PC says about background games, for a mode that nothing runs yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Facts {
    /// The co-op helper can run on this PC at all, whatever its folder.
    pub helper_runs: bool,
    /// It has a folder it can run from.
    pub helper: bool,
    pub windows_home: bool,
    /// Workstation Mode is on in its saved setup.
    pub workstation: bool,
    /// So is **Games in the background**, with the isolated sound it needs.
    pub games: bool,
    /// The gamepad driver can make a pad that one Windows session keeps to itself.
    pub driver: bool,
    /// Workstation's own check of this PC is still under way.
    pub checking: bool,
}

/// Why no game can start in the background on this PC, whichever device asks. The console locks
/// **Stream in the background** for exactly these, and a launch is refused with the same words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Closed {
    InvalidMode,
    HelperCantRun,
    NoHelper,
    WindowsHome,
    NoWorkstation,
    GamesOff,
    NoDriver,
    Checking,
    /// Workstation's own checks have not passed, or not since the driver came.
    NotReady,
}

impl Closed {
    pub const ALL: [Self; 9] = [
        Self::InvalidMode,
        Self::HelperCantRun,
        Self::NoHelper,
        Self::WindowsHome,
        Self::NoWorkstation,
        Self::GamesOff,
        Self::NoDriver,
        Self::Checking,
        Self::NotReady,
    ];

    /// For a host where nothing has registered to run the games of Workstation. What a person has to
    /// change first comes first.
    pub fn of(mode: &Result<Mode, String>, facts: Facts) -> Option<Self> {
        match mode {
            Err(_) => Some(Self::InvalidMode),
            Ok(Mode::Nucleus) if !facts.helper_runs => Some(Self::HelperCantRun),
            Ok(Mode::Nucleus) => (!facts.helper).then_some(Self::NoHelper),
            Ok(Mode::Workstation) => Some(if facts.windows_home {
                Self::WindowsHome
            } else if !facts.workstation {
                Self::NoWorkstation
            } else if !facts.games {
                Self::GamesOff
            } else if !facts.driver {
                Self::NoDriver
            } else if facts.checking {
                Self::Checking
            } else {
                Self::NotReady
            }),
        }
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::InvalidMode => INVALID,
            Self::HelperCantRun => {
                "The co-op helper can’t run on this PC. It needs Windows 10 version 1903 or later and an installed Rubylight, not the portable one."
            }
            Self::NoHelper => {
                "The co-op helper runs the background games of this PC, and it is not set up. Choose its folder under Settings › Games › Play together."
            }
            Self::WindowsHome => {
                "Windows Home can’t open the separate Windows session that the second desktop needs for a background game. For supported games, choose Co-op helper under Settings › Games › Play together › Background game mode."
            }
            Self::NoWorkstation => {
                "The second desktop is not set up for background games on this PC. In Rubylight’s console, set up the second desktop and turn on Games in the background. For supported games, you can also choose Co-op helper under Settings › Games › Play together › Background game mode."
            }
            Self::GamesOff => {
                "To enable background games, turn on Games in the background and Isolated audio playback under Second desktop › Edit setup › Picture and sound in Rubylight’s console."
            }
            Self::NoDriver => {
                "Rubylight’s gamepad driver on this PC is missing or too old to keep a device’s controller apart from the PC’s own. Run the setup of the current Rubylight with its gamepad driver."
            }
            Self::Checking => {
                "Rubylight is still checking whether this PC can run games in the background. Try again in a minute."
            }
            Self::NotReady => {
                "The second desktop did not pass its checks for background games on this PC. Open Second desktop in Rubylight’s console, follow the instructions and restart Rubylight."
            }
        }
    }

    /// The same for a device whose launch was refused, with the way back to an ordinary stream.
    pub fn refusal(self) -> &'static str {
        static TEXTS: LazyLock<[String; Closed::ALL.len()]> = LazyLock::new(|| {
            Closed::ALL.map(|closed| {
                let reason = closed.reason();
                format!(
                    "{reason} To stream as usual, turn off Stream in the background for this device or game in Rubylight’s console."
                )
            })
        });
        &TEXTS[self as usize]
    }

    /// Whether a launch was refused with one of these.
    pub fn refused_with(message: &str) -> bool {
        Self::ALL.iter().any(|closed| closed.refusal() == message)
    }
}

/// Whether a game can start in the background on this PC, as the console reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Offer {
    pub open: bool,
    pub closed: Option<Closed>,
    pub reason: Option<&'static str>,
}

impl From<Option<Closed>> for Offer {
    fn from(closed: Option<Closed>) -> Self {
        Self {
            open: closed.is_none(),
            closed,
            reason: closed.map(Closed::reason),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub mode: Option<Mode>,
    pub label: &'static str,
    pub reason: &'static str,
}

impl Decision {
    pub fn for_setting(value: &str, closed: Option<Closed>) -> Self {
        let mode = parse(value).ok();
        let (label, open) = match mode {
            Some(Mode::Workstation) => (
                "Second desktop",
                "Background games run in an isolated Windows session.",
            ),
            Some(Mode::Nucleus) => (
                "Co-op helper",
                "The PC owner selected the co-op helper for background games.",
            ),
            None => ("Invalid background game mode", INVALID),
        };
        // The panels say themselves when the helper has no folder.
        let closed = closed.filter(|closed| *closed != Closed::NoHelper);
        Self {
            mode,
            label,
            reason: closed.map_or(open, Closed::reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// Every way a PC can stand, and what the host says to the console. The console's own tests read
    /// this file too, so neither side can change its half alone.
    const OFFERS: &str = include_str!("offers.json");

    #[test]
    fn the_console_reads_what_the_host_says() {
        let cases: Vec<Value> = serde_json::from_str(OFFERS).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for case in &cases {
            let closed = if case["runs"] == true {
                None
            } else {
                let facts = serde_json::from_value(case["facts"].clone()).unwrap();
                Closed::of(&parse(case["mode"].as_str().unwrap()), facts)
            };
            assert_eq!(json!(Offer::from(closed)), case["offer"], "{case}");
            seen.extend(closed);
        }
        assert!(seen.into_iter().eq(Closed::ALL), "a reason has no case");
        assert!(cases.iter().any(|case| case["offer"]["open"] == true));
    }

    #[test]
    fn a_closed_background_says_why_and_how_to_stream_as_usual() {
        let mut texts = std::collections::BTreeSet::new();
        for (index, closed) in Closed::ALL.into_iter().enumerate() {
            assert_eq!(closed as usize, index);
            let (reason, refusal) = (closed.reason(), closed.refusal());
            assert!(reason.ends_with('.') && !reason.contains('\''), "{reason}");
            assert!(!reason.contains("turn off Stream in the background"));
            assert!(
                refusal.starts_with(reason)
                    && refusal.contains("turn off Stream in the background")
            );
            assert!(Closed::refused_with(refusal) && !Closed::refused_with(reason));
            assert!(texts.insert(reason), "{reason}");
        }
    }

    #[test]
    fn only_an_explicit_helper_choice_can_use_it() {
        for value in [
            "",
            " WorkStation ",
            "auto",
            " Child_Session ",
            "virtual_display",
            " NUCLEUS ",
        ] {
            assert_eq!(parse(value), Ok(Mode::Workstation));
            let blocked = Decision::for_setting(value, Some(Closed::NoWorkstation));
            assert_eq!(blocked.mode, Some(Mode::Workstation));
            assert_eq!(blocked.label, "Second desktop");
            assert_eq!(blocked.reason, Closed::NoWorkstation.reason());
            assert_ne!(Decision::for_setting(value, None).reason, blocked.reason);
        }
        for value in ["coop_helper", " COOP_HELPER "] {
            assert_eq!(parse(value), Ok(Mode::Nucleus));
            let chosen = Decision::for_setting(value, Some(Closed::NoHelper));
            assert_eq!(chosen, Decision::for_setting(value, None));
            assert_eq!(chosen.mode, Some(Mode::Nucleus));
        }
        assert!(parse("rdp").is_err());
        assert_eq!(
            Decision::for_setting("rdp", Some(Closed::InvalidMode)).mode,
            None
        );
    }
}
