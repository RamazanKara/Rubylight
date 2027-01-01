//! What Work goes on without. Sound and the microphone are extras: if this PC can't keep one of
//! them private, the session opens once more with that one turned off. A session without sound
//! has no sound device at all, so nothing of it can reach the PC's speakers, or the other way
//! round. Everything else stays a reason not to open.

use super::{ProviderError, Refusal, RefusalReason};
use std::sync::{Arc, Mutex};

/// Why an extra is missing, for each one that is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    pub playback: Option<Refusal>,
    pub microphone: Option<Refusal>,
}

/// What the newest session does without. The host reads it while the session is open.
#[derive(Clone, Debug, Default)]
pub struct Without(Arc<Mutex<Missing>>);

impl Without {
    pub fn get(&self) -> Missing {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, missing: Missing) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = missing;
    }
}

/// What the person wants of a session, less what it has to do without.
pub struct Extras {
    playback: bool,
    microphone: bool,
    without: Without,
}

impl Extras {
    pub fn new(playback: bool, microphone: bool, without: Without) -> Self {
        Self {
            playback,
            microphone,
            without,
        }
    }

    pub fn playback(&self) -> bool {
        self.playback && self.without.get().playback.is_none()
    }

    pub fn microphone(&self) -> bool {
        self.microphone && self.without.get().microphone.is_none()
    }

    /// A new session. What the PC's own sound devices held back can work again by now, and a
    /// look at them takes no sign-in. What failed inside a session stays off until the next check.
    pub(super) fn begin(&self) {
        let stays = |why: &Refusal| {
            !matches!(
                why.reason,
                RefusalReason::OwnerPlayback | RefusalReason::OwnerMicrophone
            )
        };
        let Missing {
            playback,
            microphone,
        } = self.without.get();
        self.without.set(Missing {
            playback: playback.filter(stays),
            microphone: microphone.filter(stays),
        });
    }

    /// Whether `why` is about an extra that was on, so that a session without it can open.
    pub(super) fn go_without(&self, why: Refusal) -> bool {
        let mut missing = self.without.get();
        match why.reason {
            RefusalReason::OwnerPlayback | RefusalReason::ChildAudio if self.playback() => {
                missing.playback = Some(why);
            }
            // The microphone needs a sound device in the session too.
            RefusalReason::OwnerMicrophone
            | RefusalReason::ChildMicrophone
            | RefusalReason::ChildAudio
                if self.microphone() =>
            {
                missing.microphone = Some(why);
            }
            _ => return false,
        }
        tracing::warn!(%why, "Work opens without an extra that this PC can't keep private");
        self.without.set(missing);
        true
    }
}

/// Whether the reason may still come with the End, so that only the End can tell.
pub(super) fn may_name_an_extra(error: &ProviderError) -> bool {
    Refusal::from_error(error).is_none_or(|why| {
        matches!(
            why.reason,
            RefusalReason::OwnerPlayback
                | RefusalReason::OwnerMicrophone
                | RefusalReason::ChildAudio
                | RefusalReason::ChildMicrophone
        )
    })
}
