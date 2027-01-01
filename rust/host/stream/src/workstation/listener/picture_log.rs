//! What this PC's log says about the picture of Work: that this PC agreed to send it, that it
//! got through, or why none came. A device asks again and again, so each line is written once
//! until something else happens.

use butterpollo_session::workstation::provider::CoordinatorError;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct PictureLog {
    /// Why this PC refused the last request.
    refused: Option<String>,
    /// What the log says last about each window.
    told: BTreeMap<u64, Told>,
    /// Windows that gave a picture since this PC agreed last.
    shown: BTreeSet<u64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Told {
    Agreed,
    Shown,
    Failed(String),
}

impl PictureLog {
    /// This PC agreed to show `windows`.
    pub(super) fn agreed(&mut self, windows: &[u64]) {
        self.shown.clear();
        if self.refused.take().is_some() {
            self.told.clear();
        }
        for &window in windows {
            if !self.told.contains_key(&window) {
                self.tell(window, Told::Agreed);
            }
        }
    }

    /// True if the log says it now.
    pub(super) fn refused(&mut self, cause: String) -> bool {
        let news = self.refused.as_ref() != Some(&cause);
        if news {
            tracing::warn!(cause, "this PC can't show Work");
            self.refused = Some(cause);
        }
        news
    }

    pub(super) fn picture(&mut self, window: u64) {
        self.shown.insert(window);
        self.tell(window, Told::Shown);
    }

    /// `window` stopped. People close windows, so that is news only if it gave no picture.
    pub(super) fn stopped(&mut self, window: u64, error: &CoordinatorError) {
        if self.shown.remove(&window) {
            tracing::debug!(window, ?error, "a window of Work stopped");
        } else {
            self.tell(window, Told::Failed(format!("{error:?}")));
        }
    }

    fn tell(&mut self, window: u64, now: Told) -> bool {
        let news = self.told.get(&window) != Some(&now);
        if news {
            match &now {
                Told::Agreed => tracing::info!(window, "this PC agreed to show a window of Work"),
                Told::Shown => tracing::info!(window, "a window of Work gives pictures"),
                Told::Failed(cause) => {
                    tracing::warn!(window, cause, "a window of Work gave no picture");
                }
            }
            self.told.insert(window, now);
        }
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::workstation::provider::ProviderError;

    #[test]
    fn switch_presentation_back_to_apps_then_try_the_desktop_again() {
        let mut log = PictureLog::default();
        let desktop = (1_u64 << 53) - 1;
        let app = 1;
        log.agreed(&[app]);
        log.picture(app);

        log.agreed(&[desktop]);
        assert_eq!(log.told[&desktop], Told::Agreed);
        // Returning to Apps withdraws approval for the old feed. The app already
        // had a picture, so nothing new is logged for it when it comes back.
        let stale =
            CoordinatorError::Policy(butterpollo_session::workstation::Refusal::StaleAttachment);
        log.stopped(desktop, &stale);
        let stopped = Told::Failed("Policy(StaleAttachment)".into());
        assert_eq!(log.told[&desktop], stopped);
        log.agreed(&[app]);
        log.picture(app);
        assert_eq!(log.told[&desktop], stopped);

        // A second agreement is silent, and a frame is news even before delivery.
        log.agreed(&[desktop]);
        assert_eq!(log.told[&desktop], stopped);
        log.picture(desktop);
        assert_eq!(log.told[&desktop], Told::Shown);
    }

    #[test]
    fn trouble_is_told_once_until_something_else_happens() {
        let mut log = PictureLog::default();
        let encoder = CoordinatorError::Provider(ProviderError::failed("no encoder"));
        let failed = Told::Failed(format!("{encoder:?}"));

        // The device asks again after every failure. Window 1 works all the time.
        for _ in 0..2 {
            log.agreed(&[1, 2]);
            log.picture(1);
            log.stopped(2, &encoder);
            assert_eq!(log.told[&1], Told::Shown);
            assert_eq!(log.told[&2], failed);
            assert!(!log.tell(2, Told::Failed(format!("{encoder:?}"))));
        }

        // Its picture comes back. Then the person closes it.
        log.agreed(&[1, 2]);
        log.picture(2);
        log.stopped(2, &encoder);
        assert_eq!(log.told[&2], Told::Shown, "closing a window is no trouble");

        // The next one gives none again.
        log.agreed(&[1, 2]);
        log.stopped(2, &encoder);
        assert_eq!(log.told[&2], failed);
    }

    #[test]
    fn a_refusal_is_told_once_until_this_pc_agrees() {
        let mut log = PictureLog::default();
        log.agreed(&[1]);
        log.picture(1);
        assert!(log.refused("no display".to_owned()));
        assert!(!log.refused("no display".to_owned()));
        assert!(log.refused("no permission".to_owned()));
        // Afterwards the log says that this PC agreed and that a picture came.
        log.agreed(&[1]);
        assert_eq!(log.told[&1], Told::Agreed);
        assert!(log.refused("no permission".to_owned()));
    }
}
