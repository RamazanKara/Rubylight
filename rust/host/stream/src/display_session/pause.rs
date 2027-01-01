//! When an exclusive stream that nobody watches gives a Mac's other displays back. It may keep its
//! own far longer, for a suspended game or a lost connection.

use super::scale::holds_layout_while_paused;
use butterpollo_config::config::Config;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Pause {
    /// The restore delay. None for a layout that leaves the other displays on, and for one the user
    /// wants to stay while the stream is paused.
    after: Option<Duration>,
    since: Option<Instant>,
}

impl Pause {
    pub fn new(config: &Config, exclusive: bool) -> Self {
        let gives_back = exclusive && !holds_layout_while_paused(config, exclusive);
        Self {
            after: gives_back.then(|| config.dd_config_revert_delay()),
            since: None,
        }
    }

    /// Whether the stream has been paused for the whole delay.
    pub fn over(&mut self, active: bool, now: Instant) -> bool {
        if active {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        self.after
            .is_some_and(|after| now.duration_since(since) >= after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused_for(config: &str, exclusive: bool, paused: Duration) -> bool {
        let mut pause = Pause::new(&Config::parse(config).unwrap(), exclusive);
        let start = Instant::now();
        assert!(!pause.over(true, start));
        let first = pause.over(false, start + Duration::from_secs(60));
        assert_eq!(first, config == "dd_config_revert_delay=0");
        pause.over(false, start + Duration::from_secs(60) + paused)
    }

    #[test]
    fn a_paused_exclusive_stream_gives_the_displays_back_after_the_restore_delay() {
        let (short, hours) = (Duration::from_millis(2900), Duration::from_secs(7200));
        assert!(!paused_for("", true, short));
        assert!(paused_for("", true, Duration::from_secs(3)));
        // However long it keeps its own display.
        let kept = "dd_disconnect_behavior=keep_while_paused";
        assert!(paused_for(kept, true, Duration::from_secs(3)));
        assert!(paused_for("dd_config_revert_delay=0", true, Duration::ZERO));
        // The user's own choices.
        assert!(!paused_for("dd_hold_layout_while_paused=true", true, hours));
        assert!(!paused_for("dd_config_revert_delay=10000", true, short * 3));
        assert!(!paused_for("", false, hours));
    }

    #[test]
    fn a_return_starts_the_delay_again() {
        let mut pause = Pause::new(&Config::parse("").unwrap(), true);
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        assert!(!pause.over(false, after(0)));
        assert!(!pause.over(true, after(2)));
        assert!(!pause.over(false, after(4)));
        assert!(!pause.over(false, after(6)));
        assert!(pause.over(false, after(7)));
        // And stays over until then.
        assert!(pause.over(false, after(8)));
        assert!(!pause.over(true, after(9)));
    }
}
