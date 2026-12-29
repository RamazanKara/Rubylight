//! Negative evidence about Windows game controller visibility. A session
//! property is neither exclusive ownership nor proof of input delivery.
//! In particular, Raw Input can omit devices redirected over RDP.

use super::refusal::Refusal;
use crate::workstation::supervisor::RefusalReason;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    Unknown,
    Changed,
    Unrestricted,
    OtherSession,
    UnmappedXinput,
    SessionScoped,
    NoneVisible,
}

impl Exposure {
    /// An independent input provider must still prove the actual route.
    /// This check can only veto an otherwise approved game launch.
    pub fn blocks_launch(self) -> bool {
        !matches!(self, Self::NoneVisible | Self::SessionScoped)
    }

    /// What the device is told when this keeps its game closed.
    pub fn refusal(self) -> Option<Refusal> {
        match self {
            Self::NoneVisible | Self::SessionScoped => None,
            Self::Unrestricted | Self::UnmappedXinput => Some(Refusal::PcController),
            Self::Unknown | Self::Changed | Self::OtherSession => Some(Refusal::Controllers),
        }
    }

    /// The same as the game's worker says it to the host.
    pub fn reason(self) -> RefusalReason {
        match self.refusal() {
            Some(Refusal::PcController) => RefusalReason::PcController,
            _ => RefusalReason::Controllers,
        }
    }

    /// The check for a game that has a private pad. That pad fills an XInput
    /// slot, which [`Self::classify`] can't tell from a real controller's.
    /// `interfaces` is what every XInput interface present answered from
    /// inside `session`, and `slots` how many players XInput reads there.
    pub fn with_private_pad(
        session: u32,
        collections: impl IntoIterator<Item = Option<u32>>,
        interfaces: impl IntoIterator<Item = Owner>,
        slots: usize,
    ) -> Self {
        let visible = Self::classify(session, collections, false);
        if visible.blocks_launch() {
            return visible;
        }
        let mut own = 0;
        for owner in interfaces {
            match owner {
                Owner::Session(id) if id == session => own += 1,
                // The driver let us in and names somebody else's session.
                Owner::Session(_) => return Self::OtherSession,
                Owner::Hidden => {}
                Owner::Foreign => return Self::UnmappedXinput,
            }
        }
        match (own, slots) {
            (1, 1) => Self::SessionScoped,
            // XInput has not numbered the pad yet, or it is gone.
            (0 | 1, 0) => Self::Changed,
            _ => Self::UnmappedXinput,
        }
    }

    /// The check for a game that reads its pad through Rubylight's own
    /// XInput library ([`PadReader::OwnLibrary`]). That library opens no
    /// device but the pads our driver keeps to `session`, so every other
    /// controller the session can see is none of the game's XInput players:
    /// only the session's own pad has to be there, alone. `own` is what each
    /// pad of ours that answered from inside `session` said.
    pub fn with_own_reader(session: u32, own: impl IntoIterator<Item = Owner>) -> Self {
        if matches!(session, 0 | u32::MAX) {
            return Self::Unknown;
        }
        let mut pads = 0;
        for owner in own {
            match owner {
                Owner::Session(id) if id == session => pads += 1,
                // The driver let us in and names somebody else's session.
                Owner::Session(_) => return Self::OtherSession,
                Owner::Hidden | Owner::Foreign => {}
            }
        }
        match pads {
            1 => Self::SessionScoped,
            // The pad is gone, or not there yet.
            0 => Self::Changed,
            _ => Self::UnmappedXinput,
        }
    }

    /// Each entry is one visible game control collection. None means a
    /// positively missing session property. A failed query must instead
    /// discard the observation and return Unknown.
    pub fn classify(
        session: u32,
        sessions: impl IntoIterator<Item = Option<u32>>,
        xinput_present: bool,
    ) -> Self {
        if matches!(session, 0 | u32::MAX) {
            return Self::Unknown;
        }
        let mut result = if xinput_present {
            Self::UnmappedXinput
        } else {
            Self::NoneVisible
        };
        for owner in sessions {
            match owner {
                None => return Self::Unrestricted,
                Some(id) if id != session => result = Self::OtherSession,
                Some(_) if result == Self::NoneVisible => result = Self::SessionScoped,
                _ => {}
            }
        }
        result
    }
}

/// Whose pad one XInput interface is, asked from inside a Windows session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Our driver answered and enforces this session.
    Session(u32),
    /// Our device, and its driver refused us: another session's.
    Hidden,
    /// It does not know the question. A real controller, or somebody
    /// else's virtual one, which every session can read.
    Foreign,
}

/// How a background game reads its pad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PadReader {
    /// Through Windows, which shows a game every controller of the PC. The
    /// game's session may see no controller but its own pad.
    #[default]
    Windows,
    /// Through Rubylight's own XInput library, which the owner of the PC put
    /// beside the game. It shows the game the pads of its session and nothing
    /// else. What the game reads past XInput is the owner's to know.
    OwnLibrary,
}

impl PadReader {
    /// `own_library`: the host found the library beside the game when it started it.
    pub fn of_game(own_library: bool) -> Self {
        if own_library {
            Self::OwnLibrary
        } else {
            Self::Windows
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Exposure::{self, *};
    use super::{Owner, Refusal};

    #[test]
    fn a_game_reads_through_windows_unless_the_host_found_the_library() {
        use super::PadReader;
        assert_eq!(PadReader::of_game(false), PadReader::Windows);
        assert_eq!(PadReader::of_game(true), PadReader::OwnLibrary);
        assert_eq!(PadReader::default(), PadReader::Windows);
    }

    #[test]
    fn a_game_with_the_library_needs_its_own_pad_and_minds_no_other() {
        let check = |own: &[Owner]| Exposure::with_own_reader(3, own.iter().copied());
        for others in [
            &[][..],
            &[Owner::Foreign],
            &[Owner::Hidden, Owner::Foreign, Owner::Foreign],
        ] {
            let mut pads = others.to_vec();
            assert_eq!(check(&pads), Changed, "{others:?}");
            pads.push(Owner::Session(3));
            assert_eq!(check(&pads), SessionScoped, "{others:?}");
            assert!(!SessionScoped.blocks_launch());
            // The library would show the game two players.
            pads.push(Owner::Session(3));
            assert_eq!(check(&pads), UnmappedXinput, "{others:?}");
        }
        assert_eq!(check(&[Owner::Session(3), Owner::Session(1)]), OtherSession);
        for session in [0, u32::MAX] {
            let own = [Owner::Session(session)];
            assert_eq!(Exposure::with_own_reader(session, own), Unknown);
        }
    }

    #[test]
    fn a_private_pad_counts_only_alone_and_in_its_own_session() {
        let check = |interfaces: &[Owner], slots| {
            Exposure::with_private_pad(3, [], interfaces.iter().copied(), slots)
        };
        assert_eq!(check(&[Owner::Session(3)], 1), SessionScoped);
        // The PC's own private pads stay invisible to the game.
        assert_eq!(
            check(&[Owner::Hidden, Owner::Session(3), Owner::Hidden], 1),
            SessionScoped
        );
        for (interfaces, slots, expected) in [
            (&[Owner::Session(3), Owner::Foreign][..], 2, UnmappedXinput),
            (&[Owner::Session(3), Owner::Foreign], 1, UnmappedXinput),
            (&[Owner::Foreign], 1, UnmappedXinput),
            // A slot nobody accounts for, or two pads of one session.
            (&[Owner::Session(3)], 2, UnmappedXinput),
            (&[Owner::Session(3), Owner::Session(3)], 2, UnmappedXinput),
            (&[], 1, UnmappedXinput),
            (&[Owner::Hidden], 1, UnmappedXinput),
            (&[Owner::Session(1)], 1, OtherSession),
            (&[Owner::Session(3)], 0, Changed),
            (&[], 0, Changed),
        ] {
            assert_eq!(check(interfaces, slots), expected, "{interfaces:?} {slots}");
            assert!(expected.blocks_launch());
        }
        for session in [0, u32::MAX] {
            assert_eq!(
                Exposure::with_private_pad(session, [], [Owner::Session(session)], 1),
                Unknown
            );
        }
        // A joystick that Raw Input lists vetoes whatever XInput says.
        assert_eq!(
            Exposure::with_private_pad(3, [None], [Owner::Session(3)], 1),
            Unrestricted
        );
        assert_eq!(
            Exposure::with_private_pad(3, [Some(1)], [Owner::Session(3)], 1),
            OtherSession
        );
    }

    #[test]
    fn a_refusal_names_the_pcs_controller_only_when_there_is_one() {
        for state in [
            Unknown,
            Changed,
            Unrestricted,
            OtherSession,
            UnmappedXinput,
            SessionScoped,
            NoneVisible,
        ] {
            assert_eq!(state.refusal().is_some(), state.blocks_launch());
            if let Some(refusal) = state.refusal() {
                assert_eq!(Refusal::opening(&state.reason().into_error()), refusal);
            }
        }
        assert_eq!(UnmappedXinput.refusal(), Some(Refusal::PcController));
        assert_eq!(Unrestricted.refusal(), Some(Refusal::PcController));
        assert_eq!(Changed.refusal(), Some(Refusal::Controllers));
    }

    #[test]
    fn only_a_restricted_collection_contributes_session_evidence() {
        for session in [0, u32::MAX] {
            assert_eq!(Exposure::classify(session, [None], false), Unknown);
        }
        assert_eq!(Exposure::classify(3, [], false), NoneVisible);
        assert_eq!(
            Exposure::classify(3, [Some(3), Some(3)], false),
            SessionScoped
        );
        // Zero restricts access to services. It is not a missing property.
        for other in [0, 1, u32::MAX] {
            for xinput in [false, true] {
                assert_eq!(
                    Exposure::classify(3, [Some(other), Some(3)], xinput),
                    OtherSession
                );
                for owners in [[Some(other), None, Some(3)], [None, Some(other), Some(3)]] {
                    assert_eq!(Exposure::classify(3, owners, xinput), Unrestricted);
                }
            }
        }
    }

    #[test]
    fn ambiguous_or_shared_controls_veto_an_otherwise_approved_game() {
        for state in [Unknown, Changed, Unrestricted, OtherSession, UnmappedXinput] {
            assert!(state.blocks_launch());
        }
        assert!(!NoneVisible.blocks_launch());
        assert!(!SessionScoped.blocks_launch());
    }

    #[test]
    fn xinput_slot_numbers_never_inherit_an_unrelated_hid_restriction() {
        assert_eq!(Exposure::classify(3, [], true), UnmappedXinput);
        assert_eq!(Exposure::classify(3, [Some(3)], true), UnmappedXinput);
        assert_eq!(Exposure::classify(3, [None], true), Unrestricted);
    }
}
