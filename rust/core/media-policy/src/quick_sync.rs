//! Whether Intel Quick Sync's pictures are converted on the compute queue, beside a game's own
//! graphics work, instead of on the graphics queue. Off unless a person turns it on. Whatever goes
//! wrong ends it for the encoder at hand, once and with a sentence for the stream's warnings, and
//! the pictures go on in the usual way.

use butterpollo_config::config::Config;

pub const SETTING: &str = "quicksync_d3d12_conversion";

/// Why a picture cannot be converted there, before anything is tried.
pub const MAIN_MEMORY: &str =
    "the graphics driver takes pictures only from the PC's main memory here";
pub const NOT_SHARED: &str = "the captured picture cannot be shared for it";

/// The choice for one encoder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Beside {
    wanted: bool,
    fell_back: bool,
}

impl Beside {
    /// `allowed` is false while the stream keeps its conversion on the graphics queue after
    /// encoder failures.
    pub fn new(config: &Config, allowed: bool) -> Self {
        Self {
            wanted: allowed && config.boolean(SETTING, false),
            fell_back: false,
        }
    }

    pub fn wanted(&self) -> bool {
        self.wanted
    }

    /// Whether a wanted compute conversion stopped and fell back to the graphics queue.
    pub fn fell_back(&self) -> bool {
        self.fell_back
    }

    /// What rules a picture out: where the encoder wants it, and whether its texture is shared.
    pub fn refusal(&self, on_card: bool, shared: bool) -> Option<&'static str> {
        match (on_card, shared) {
            _ if !self.wanted => None,
            (false, _) => Some(MAIN_MEMORY),
            (true, false) => Some(NOT_SHARED),
            (true, true) => None,
        }
    }

    /// Back to the usual way for good. The sentence is there the first time only.
    pub fn stop(&mut self, reason: &str) -> Option<String> {
        if !std::mem::take(&mut self.wanted) {
            return None;
        }
        self.fell_back = true;
        Some(format!(
            "Intel Quick Sync went back to the usual way of preparing pictures for this stream ({reason}). The stream goes on. If this repeats, update the Intel graphics driver or turn off “Prepare Intel pictures beside the game” in Settings."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(value: &str) -> Beside {
        let config = Config::parse(&format!("{SETTING} = {value}\n")).unwrap();
        Beside::new(&config, true)
    }

    #[test]
    fn it_is_off_until_a_person_turns_it_on() {
        assert!(!Beside::new(&Config::default(), true).wanted());
        assert!(!asked("false").wanted());
        assert!(asked("true").wanted());
        let config = Config::parse(&format!("{SETTING} = true\n")).unwrap();
        assert!(!Beside::new(&config, false).wanted());
    }

    #[test]
    fn off_neither_refuses_nor_says_anything() {
        let mut off = Beside::default();
        for (on_card, shared) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(off.refusal(on_card, shared), None);
        }
        assert_eq!(off.stop("anything"), None);
        assert!(!off.fell_back());
    }

    #[test]
    fn only_a_shared_picture_on_the_card_qualifies() {
        let on = asked("true");
        assert_eq!(on.refusal(true, true), None);
        assert_eq!(on.refusal(true, false), Some(NOT_SHARED));
        assert_eq!(on.refusal(false, true), Some(MAIN_MEMORY));
        assert_eq!(on.refusal(false, false), Some(MAIN_MEMORY));
    }

    #[test]
    fn it_stops_once_for_good_and_names_the_reason_and_the_setting() {
        let mut on = asked("true");
        assert!(!on.fell_back());
        let said = on.stop("the driver refused P010").unwrap();
        assert!(said.contains("(the driver refused P010)"));
        assert!(said.contains(&label()), "{said}");
        assert!(!on.wanted());
        assert!(on.fell_back());
        assert_eq!(on.stop("again"), None);
        assert!(on.fell_back());
        assert_eq!(on.refusal(true, false), None);
    }

    /// The setting's name in the console, which the warning sends people to.
    fn label() -> String {
        let settings = include_str!("../../config/settings.d/04-video-encoders.toml");
        let at = settings.find(&format!("key = \"{SETTING}\"\n")).unwrap();
        let line = settings[at..]
            .lines()
            .find_map(|line| line.strip_prefix("label = "));
        line.unwrap().trim_matches('"').to_owned()
    }
}
