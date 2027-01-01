//! Why a background game stays closed or ends, in the words its device
//! shows. Each one says what to do next where something can be done.

use crate::workstation::{provider::ProviderError, supervisor::RefusalReason};
use std::fmt;

const CONTROLLERS_CHANGED: &str =
    "The controllers at the PC changed, so your stream ended. Start the game again.";
const CONTROLLER_CAME: &str = "A controller was connected at the PC or in another stream. The game would read it too, so Rubylight closed the game. Disconnect that controller, then start the game again.";
const SOUND_CHANGED: &str = "The PC’s sound devices changed, so Rubylight could no longer keep the game’s sound to you and closed it.";
pub(super) const SESSION_LOST: &str = "The game’s Windows session ended, and the game with it.";

/// The game was not started, or its device was not let back in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Workstation Mode is off, or its own checks have not passed.
    NotReady,
    WorkOpen,
    OtherPlayer,
    OtherGame,
    Closing,
    NoExecutable,
    Launcher,
    Options,
    AntiCheat,
    AlreadyOpen,
    /// The graphics card's own memory is nearly full.
    CardFull,
    /// The client can't take this stream: not Nightjar, or no encryption.
    Client,
    /// The game's worker sends stereo only.
    Surround,
    /// Windows opened no separate session, or its worker did not answer.
    Session,
    /// The worker or the sign-in said what was wrong.
    Worker(RefusalReason),
    Picture,
    /// The graphics card started no encoder for the stream.
    Encoder,
    Sound,
    /// This build can't make a pad that one Windows session keeps to itself.
    NoPrivatePad,
    /// Another controller is readable from the game's session.
    PcController,
    Controllers,
    /// One became readable there while the game ran, which ended its session.
    ControllerCame,
    /// As before, with a controller that left or other ones than at the start.
    ControllersChanged,
    /// The sound devices on either side of the session changed while the game ran.
    SoundChanged,
    Start,
    NoWindow,
    Exited,
    TooSlow,
    NotAllowed,
    Cancelled,
}

impl Refusal {
    /// Why no session was opened for a game. [`Self::Session`] is left for an error that came
    /// without a reason.
    pub fn opening(error: &ProviderError) -> Self {
        match RefusalReason::from_error(error) {
            Some(RefusalReason::OwnerPlayback | RefusalReason::ChildAudio) => Self::Sound,
            Some(RefusalReason::Game | RefusalReason::Application) => Self::Start,
            Some(RefusalReason::PcController) => Self::PcController,
            Some(RefusalReason::Controllers) => Self::Controllers,
            Some(reason) => Self::Worker(reason),
            None => Self::Session,
        }
    }

    pub const fn text(self) -> &'static str {
        match self {
            Self::NotReady => {
                "To play games in the background, finish setting up the second desktop in Rubylight’s console."
            }
            Self::WorkOpen => {
                "End the active second desktop session on this PC before starting the game."
            }
            Self::OtherPlayer => {
                "Another device is playing a background game on this PC. Only one can run at a time."
            }
            Self::OtherGame => {
                "Your last background game is still open. Quit it, then start this one."
            }
            Self::Closing => "The last background game is still closing. Try again in a moment.",
            Self::NoExecutable => {
                "Rubylight could not verify the game’s own .exe. If it runs without a launcher, add its .exe under Games → Add games → Choose a program."
            }
            Self::Launcher => {
                "Background games cannot start a launcher. Under Games → Add games → Choose a program, select the game’s own .exe."
            }
            Self::Options => {
                "This library entry starts its game with extra options, which background games don’t support yet."
            }
            Self::AntiCheat => {
                "This game uses anti-cheat, so Rubylight doesn’t run it in the background."
            }
            Self::AlreadyOpen => "This game is already open on the PC. Close it there first.",
            Self::CardFull => {
                "The PC’s graphics card has too little free memory for another game. Close a game or program there, then try again."
            }
            Self::Client => {
                "Background games need a current version of Nightjar with an encrypted stream. To stream as usual, turn off Stream in the background for this device in Rubylight’s console."
            }
            Self::Surround => {
                "Background games have stereo sound. Set the sound of this device to stereo, then start the game again."
            }
            Self::Session => {
                "Windows could not open a separate session for the game. Sign in at the PC, then check Second desktop in Rubylight’s console."
            }
            Self::Worker(reason) => reason.text(),
            Self::Picture => {
                "Rubylight could not confirm a separate picture for the game, so it stayed closed. Check Second desktop in Rubylight’s console."
            }
            Self::Encoder => {
                "The PC’s graphics card could not start another stream. End a stream or recording there, then try again."
            }
            Self::Sound => {
                "Rubylight could not confirm that only you hear the game, so it stayed closed. Check the virtual speakers under Second desktop in Rubylight’s console."
            }
            Self::NoPrivatePad => {
                "This version of Rubylight can’t keep your controller apart from the PC’s own, so the game stayed closed."
            }
            Self::PcController => {
                "A controller is connected to the PC or used in another stream, and the game would read it too. Disconnect it there, then start the game again."
            }
            Self::Controllers => {
                "Rubylight could not confirm that only your controller reaches the game, so it stayed closed. Try again."
            }
            Self::ControllerCame => CONTROLLER_CAME,
            Self::ControllersChanged => CONTROLLERS_CHANGED,
            Self::SoundChanged => SOUND_CHANGED,
            Self::Start => {
                "Windows could not start the game. Check the .exe in this library entry."
            }
            Self::NoWindow => {
                "The game showed no window, so Rubylight closed it. It may be waiting for its launcher or a sign-in. Start it once at the PC, then try again."
            }
            Self::Exited => {
                "The game closed right after it started. It may need its launcher, or allow only one copy on this PC."
            }
            Self::TooSlow => "The game took too long to get ready. Try again.",
            Self::NotAllowed => {
                "This device may not start games on this PC. Check its permissions in Rubylight’s console."
            }
            Self::Cancelled => "The start was cancelled.",
        }
    }

    /// Whether a game that already runs may wait for its device's next try.
    /// Without a controller it only stands still. Without a proven sound
    /// route or worker it could be heard, or be out of reach.
    pub(super) const fn spares_the_game(self) -> bool {
        matches!(
            self,
            Self::PcController | Self::Controllers | Self::NotAllowed | Self::Cancelled
        )
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for Refusal {}

/// Why a stream that was running ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The device left, or its stream stopped by itself.
    Left,
    Quit,
    GameClosed,
    /// One came that the game would read too.
    ControllerCame,
    /// A controller went or changed at the PC.
    ControllersChanged,
    SoundLost,
    SessionLost,
    PausedTooLong,
    /// Emergency disconnect, or a withdrawn permission.
    Interrupted,
    HostStopping,
}

impl End {
    /// What the device is told. `None` where it asked for the end itself.
    pub const fn text(self) -> Option<&'static str> {
        Some(match self {
            Self::Left | Self::Quit => return None,
            Self::GameClosed => "The game closed.",
            Self::ControllerCame => CONTROLLER_CAME,
            Self::ControllersChanged => CONTROLLERS_CHANGED,
            Self::SoundLost => SOUND_CHANGED,
            Self::SessionLost => SESSION_LOST,
            Self::PausedTooLong => "The game was paused too long, so Rubylight closed it.",
            Self::Interrupted => "The stream was ended at the PC.",
            Self::HostStopping => "Rubylight is stopping on the PC, so the game was closed.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Refusal; 29] = [
        Refusal::NotReady,
        Refusal::WorkOpen,
        Refusal::OtherPlayer,
        Refusal::OtherGame,
        Refusal::Closing,
        Refusal::NoExecutable,
        Refusal::Launcher,
        Refusal::Options,
        Refusal::AntiCheat,
        Refusal::AlreadyOpen,
        Refusal::CardFull,
        Refusal::Client,
        Refusal::Surround,
        Refusal::Session,
        Refusal::Picture,
        Refusal::Encoder,
        Refusal::Sound,
        Refusal::NoPrivatePad,
        Refusal::PcController,
        Refusal::Controllers,
        Refusal::ControllerCame,
        Refusal::ControllersChanged,
        Refusal::SoundChanged,
        Refusal::Start,
        Refusal::NoWindow,
        Refusal::Exited,
        Refusal::TooSlow,
        Refusal::NotAllowed,
        Refusal::Cancelled,
    ];

    #[test]
    fn every_refusal_is_a_sentence_of_its_own() {
        let mut seen = std::collections::BTreeSet::new();
        for refusal in ALL {
            let text = refusal.text();
            assert!(text.ends_with('.') && !text.contains('\''), "{text}");
            assert!(seen.insert(text), "{text}");
        }
    }

    #[test]
    fn every_reason_of_the_worker_reaches_the_device() {
        for &reason in RefusalReason::ALL {
            let told = Refusal::opening(&reason.into_error());
            assert_ne!(told, Refusal::Session, "{reason}");
            let own = match reason {
                // Said with the game in mind.
                RefusalReason::OwnerPlayback | RefusalReason::ChildAudio => Refusal::Sound.text(),
                RefusalReason::Application => Refusal::Start.text(),
                _ => reason.text(),
            };
            assert_eq!(told.text(), own, "{reason}");
            assert!(own.ends_with('.'), "{own}");
        }
        assert_eq!(
            Refusal::opening(&ProviderError::Unavailable),
            Refusal::Session
        );
    }

    #[test]
    fn a_game_waits_only_where_it_can_be_neither_heard_nor_lost() {
        for refusal in ALL {
            assert_eq!(
                refusal.spares_the_game(),
                matches!(
                    refusal,
                    Refusal::PcController
                        | Refusal::Controllers
                        | Refusal::NotAllowed
                        | Refusal::Cancelled
                ),
                "{refusal:?}"
            );
        }
    }
}
