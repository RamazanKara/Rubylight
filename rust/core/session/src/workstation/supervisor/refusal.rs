//! What a helper may say about a refusal: a fixed reason, the fixed step that
//! failed and one Windows status number. Never text, paths or identities.

use super::ProviderError;
use crate::workstation::game::refusal::Refusal as Game;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Name every value once. The code is the wire name, the log name and the
/// only text accepted back from a helper.
macro_rules! codes {
    ($(#[$meta:meta])* $name:ident { $($(#[$note:meta])* $value:ident = $code:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
        pub enum $name {
            $($(#[$note])* #[serde(rename = $code)] $value,)+
        }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$value),+];

            pub const fn code(self) -> &'static str {
                match self {
                    $(Self::$value => $code,)+
                }
            }

            pub fn from_code(code: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.code() == code)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.code())
            }
        }
    };
}

codes! {
    RefusalReason {
        OwnerConsole = "owner_console",
        OwnerControl = "owner_control",
        OwnerSignIn = "owner_sign_in",
        OwnerIdentity = "owner_identity",
        OwnerRedirection = "owner_redirection",
        OwnerPlayback = "owner_playback",
        OwnerMicrophone = "owner_microphone",
        OwnerSecurityKey = "owner_security_key",
        ChildDesktop = "child_desktop",
        ClipboardHistory = "clipboard_history",
        ClipboardRoaming = "clipboard_roaming",
        ClipboardPrivacy = "clipboard_privacy",
        ChildAudio = "child_audio",
        ChildMicrophone = "child_microphone",
        WorkerCheck = "worker_check",
        /// One approved program. The worker itself is fine.
        Application = "application",
        /// The one program that a game's worker is there for.
        Game = "game",
        /// A controller besides the game's own is readable in its session.
        PcController = "pc_controller",
        /// Nobody can say which controllers are.
        Controllers = "controllers",
    }
}

codes! {
    /// The step within a reason. Only the host log shows it.
    RefusalStep {
        AlreadyOpen = "already_open",
        LimitedUser = "limited_user",
        InputDesktop = "input_desktop",
        ConsoleSignIn = "console_sign_in",
        ChildSessionsOff = "child_sessions_off",
        /// A child session is open already, or somebody else is signed in.
        ChildSlot = "child_slot",
        RemoteDesktopOff = "remote_desktop_off",
        RemoteDesktopPort = "remote_desktop_port",
        RemoteDesktopNla = "remote_desktop_nla",
        RemoteDesktopService = "remote_desktop_service",
        RemoteDesktopListener = "remote_desktop_listener",
        ConsoleChanged = "console_changed",
        ControlCreate = "control_create",
        ControlSettings = "control_settings",
        ControlWindow = "control_window",
        /// The number can be the count of recording functions found.
        MicrophoneHook = "microphone_hook",
        CompanionLoad = "companion_load",
        CompanionRegister = "companion_register",
        CompanionChannel = "companion_channel",
        Connect = "connect",
        /// The number is the reason in the control's disconnect event.
        Disconnected = "disconnected",
        /// Event 2055 before connection. The number is the separate extended reason.
        Disconnected2055 = "disconnected_2055",
        /// Event 2055 without an extended reason. The number is what Windows' credential
        /// package answered when asked to begin passing the same sign-in on.
        Disconnected2055Credentials = "disconnected_2055_credentials",
        /// The event never came. The number is the control's extended
        /// disconnect reason, which counts differently.
        ExtendedDisconnect = "extended_disconnect",
        /// The number is the control's last connection state.
        ConnectTimeout = "connect_timeout",
        ConnectionLost = "connection_lost",
        // How the question for the Windows password ended without one.
        /// Somebody closed our window before it, or Windows' own.
        PasswordClosed = "password_closed",
        /// Nobody answered in time.
        PasswordLate = "password_late",
        PasswordLocked = "password_locked",
        /// Another window was in front when Windows was to ask, so Windows was not told to.
        PasswordFront = "password_front",
        ChildMissing = "child_missing",
        ChildLogon = "child_logon",
        PlaybackInventory = "playback_inventory",
        PlaybackMissing = "playback_missing",
        PlaybackDefault = "playback_default",
        PlaybackShared = "playback_shared",
        PlaybackChanged = "playback_changed",
        PlaybackWatch = "playback_watch",
        /// Windows wrote a setting of the PC's virtual speakers themselves. The number is how
        /// the setting's key begins, or 0 for their volume.
        PlaybackSetting = "playback_setting",
        /// No look at the PC's sound devices was done in time. None has to be different.
        PlaybackLate = "playback_late",
        OpenTimeout = "open_timeout",
        /// The desktop thread ended without an answer.
        DesktopThread = "desktop_thread",
        /// Windows refused to start a helper.
        HelperStart = "helper_start",
        /// Windows refused to put our own job around it.
        HelperJob = "helper_job",
        /// The worker was left in a job that can end the user's programs. The number is that
        /// job's limits as Windows counts them.
        WorkerJob = "worker_job",
        /// Nobody could read them. The number is Windows' error or the reader's exit code.
        WorkerJobUnread = "worker_job_unread",
        // What ended the picture of one window.
        FeedApproval = "feed_approval",
        FeedSpeakers = "feed_speakers",
        /// The controllers in the session are other ones now.
        FeedControllers = "feed_controllers",
        /// A HID device or gamepad was plugged in. The number is its vendor and
        /// product, or 1 for a HID device and 2 for a gamepad without them.
        FeedDeviceCame = "feed_device_came",
        /// The same for one that is gone.
        FeedDeviceGone = "feed_device_gone",
        /// The worker no longer vouches for the session around the game.
        FeedPrivacy = "feed_privacy",
        FeedDisplays = "feed_displays",
        /// The program, or its window as Windows describes it. The number names what changed.
        FeedWindow = "feed_window",
        /// The window as it is captured: moved, resized, hidden or closed.
        FeedSurface = "feed_surface",
        FeedCapture = "feed_capture",
        FeedRefresh = "feed_refresh",
        FeedEncoderStart = "feed_encoder_start",
        FeedEncode = "feed_encode",
        /// The encoder's answer was no single whole picture. The number says how it differed.
        FeedEncoded = "feed_encoded",
        FeedSound = "feed_sound",
        /// Windows did not capture the game. Tried again; the picture goes on.
        FeedSoundOpen = "feed_sound_open",
    }
}

codes! {
    /// Where the question for the Windows password stands. The helper tells the host while it
    /// waits, and the console shows it. Nothing of what is typed is known to either.
    Asking {
        /// Our own window waits for a press at the PC.
        Button = "button",
        /// Windows asks in its own window.
        Windows = "windows",
        /// It asks once more, because the password before was not the right one.
        Again = "again",
        /// It has an answer and signs in.
        SigningIn = "signing_in",
    }
}

codes! {
    /// Why the PC ended the input of a window, or why a press on the full desktop did nothing.
    /// Only the host log shows it.
    InputStop {
        /// The window is another one now, or was moved, resized, hidden or closed.
        WindowChanged = "window_changed",
        /// A dialog of the same program is in front of the window.
        DialogOpen = "dialog_open",
        NotInFront = "not_in_front",
        /// It is being moved or resized, or a menu is open.
        MovedOrInMenu = "moved_or_in_menu",
        NoKeyboardFocus = "no_keyboard_focus",
        PointerOutside = "pointer_outside",
        /// Something else lies at that point of the window.
        PointerCovered = "pointer_covered",
        /// Two looks in a row never agreed.
        KeepsChanging = "keeps_changing",
        /// A press of a button that is held already.
        Protocol = "protocol",
        /// Windows refused to hand the event over.
        NotDelivered = "not_delivered",
    }
}

impl InputStop {
    /// The pointer isn't over the window. The window itself can be fine.
    pub const fn is_beside(self) -> bool {
        matches!(self, Self::PointerOutside | Self::PointerCovered)
    }
}

/// The control's own numbers for a window of Windows that somebody closed: the first one, and the
/// one that comes back after a wrong password, which ends as its plain "local disconnect".
const CLOSED_BY_THE_PERSON: [i32; 2] = [7943, 1];

impl Refusal {
    /// Windows had no sign-in to pass on to the session, which its number 2055 stands for. Only
    /// whoever knows the password can open it then.
    pub fn needs_password(self) -> bool {
        self.reason == RefusalReason::OwnerSignIn
            && match self.step {
                Some(RefusalStep::Disconnected) => self.status == Some(2055),
                Some(RefusalStep::Disconnected2055 | RefusalStep::Disconnected2055Credentials) => {
                    true
                }
                _ => false,
            }
    }

    /// How a question for the password ended that got no answer. Only for an opening that asked.
    pub fn unanswered(self) -> Option<RefusalStep> {
        match (self.reason, self.step?) {
            (RefusalReason::OwnerSignIn, RefusalStep::Disconnected)
                if self
                    .status
                    .is_some_and(|status| CLOSED_BY_THE_PERSON.contains(&status)) =>
            {
                Some(RefusalStep::PasswordClosed)
            }
            // The PC was locked before our window could open.
            (RefusalReason::OwnerConsole, RefusalStep::InputDesktop) => {
                Some(RefusalStep::PasswordLocked)
            }
            (
                RefusalReason::OwnerSignIn,
                step @ (RefusalStep::PasswordClosed
                | RefusalStep::PasswordLate
                | RefusalStep::PasswordLocked
                | RefusalStep::PasswordFront),
            ) => Some(step),
            _ => None,
        }
    }

    /// Only the PC's own virtual speakers stirred, or the look at the sound devices came too
    /// late. After a restart Windows writes a setting of them when they are opened for the first
    /// time, so this says nothing about the next opening. Every other device and every default
    /// that changed does.
    pub(super) fn can_pass_next_time(self) -> bool {
        self.reason == RefusalReason::OwnerPlayback
            && matches!(
                self.step,
                Some(RefusalStep::PlaybackSetting | RefusalStep::PlaybackLate)
            )
    }
}

impl RefusalReason {
    pub fn from_error(error: &ProviderError) -> Option<Self> {
        Refusal::from_error(error).map(|refusal| refusal.reason)
    }

    pub fn into_error(self) -> ProviderError {
        Refusal::from(self).into_error()
    }

    /// What the console says about it, and a device whose game it kept closed.
    #[cfg(target_os = "linux")]
    pub const fn text(self) -> &'static str {
        match self {
            Self::OwnerConsole | Self::OwnerSignIn => {
                "Sign in to a graphical desktop on this PC and check the second desktop again."
            }
            Self::OwnerControl => {
                "Rubylight could not start the second desktop. Check that Bubblewrap can create unprivileged user namespaces."
            }
            Self::OwnerIdentity | Self::OwnerRedirection | Self::OwnerSecurityKey => {
                "Rubylight could not verify the second desktop and its devices. End any previous session and check again."
            }
            Self::OwnerPlayback | Self::ChildAudio => {
                "The second desktop could not verify private playback. Check PipeWire and WirePlumber or turn off playback in Setup."
            }
            Self::OwnerMicrophone | Self::ChildMicrophone => {
                "The second desktop could not verify the private microphone. Check PipeWire and WirePlumber or turn off microphone forwarding in Setup."
            }
            Self::ClipboardHistory | Self::ClipboardRoaming | Self::ClipboardPrivacy => {
                "The second desktop could not verify the private clipboard. Check that Xvfb supports XFixes."
            }
            Self::ChildDesktop => {
                "The second desktop could not verify the private display. Check Xvfb, Openbox and the H.264 software encoder."
            }
            Self::WorkerCheck => {
                "Rubylight could not verify the second desktop. Check its programs, display and sound settings, then try again."
            }
            Self::Application => {
                "The second desktop can't open any approved application. Check the paths and permissions of the approved programs in Setup."
            }
            Self::Game => Game::Start.text(),
            Self::PcController => Game::PcController.text(),
            Self::Controllers => Game::Controllers.text(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub const fn text(self) -> &'static str {
        match self {
            Self::OwnerConsole => {
                "Windows could not confirm the active console for the second desktop. Sign in locally, unlock the PC and check that no child session is already running."
            }
            Self::OwnerControl => {
                "The Windows Remote Desktop control could not start or stay active in the background. Check the local Remote Desktop components and retry from the unlocked PC."
            }
            Self::OwnerSignIn => {
                "Windows did not sign in to its second session by itself. Restart this PC once, then try again."
            }
            Self::OwnerIdentity => {
                "Remote Desktop connected, but Windows could not verify a new child session for the current sign-in. Check for an existing child session before retrying."
            }
            Self::OwnerRedirection => {
                "The second desktop could not verify the Remote Desktop redirection settings. Check the Windows policies for clipboard, device, keyboard and audio redirection."
            }
            Self::OwnerPlayback => {
                "The second desktop could not set up isolated playback on the PC. Check that the virtual output is separate from the default speakers or turn off isolated playback and retry."
            }
            Self::OwnerMicrophone => {
                "The second desktop could not set up the private Remote Desktop microphone. Turn off isolated microphone in Setup and retry to check the other routes."
            }
            Self::OwnerSecurityKey => {
                "The private Remote Desktop security key channel could not start. Check the Rubylight installation and Windows policies for Remote Desktop plug-ins."
            }
            Self::ChildDesktop => {
                "Windows could not verify the isolated child desktop after sign-in. Check again. If that does not help, restart the PC."
            }
            Self::ClipboardHistory => {
                "Windows Clipboard history is turned on for the signed-in account. Turn off Clipboard history and sync (or use Repair), then try again."
            }
            Self::ClipboardRoaming => {
                "Windows Clipboard sync across devices is turned on for the signed-in account. Turn off Clipboard history and sync (or use Repair), then try again."
            }
            Self::ClipboardPrivacy => {
                "Windows could not verify that Clipboard history and cloud sync are turned off. Open Windows Settings → System → Clipboard (or use Repair), then try again."
            }
            Self::ChildAudio => {
                "Windows could not verify the isolated audio route inside the child session. Check your virtual audio devices or turn off isolated audio/microphone in Setup, then try again."
            }
            Self::ChildMicrophone => {
                "Windows could not verify the microphone inside the child session. Check microphone redirection or turn off isolated microphone in Setup and retry."
            }
            Self::WorkerCheck => {
                "Windows could not verify the private child display, encoder, input, audio, clipboard and device routes. Check child sign-in and privacy settings before retrying."
            }
            Self::Application => {
                "The second desktop can't open any approved application. Either the files were moved, Windows does not let it open them, or they were just being updated. Check the approved applications in Setup."
            }
            Self::Game => Game::Start.text(),
            Self::PcController => Game::PcController.text(),
            Self::Controllers => Game::Controllers.text(),
        }
    }

    pub fn at(self, step: RefusalStep) -> Refusal {
        Refusal {
            step: Some(step),
            ..self.into()
        }
    }
}

/// One refusal as it crosses the helper pipe.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub reason: RefusalReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<RefusalStep>,
    /// An HRESULT, a Win32 error or the number named at the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<i32>,
}

impl From<RefusalReason> for Refusal {
    fn from(reason: RefusalReason) -> Self {
        Self {
            reason,
            step: None,
            status: None,
        }
    }
}

/// `reason`, `reason/step`, `reason//status` or `reason/step/status`.
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.reason)?;
        if self.step.is_some() || self.status.is_some() {
            write!(f, "/{}", self.step.map_or("", RefusalStep::code))?;
        }
        if let Some(status) = self.status {
            write!(f, "/{status}")?;
        }
        Ok(())
    }
}

impl Refusal {
    /// Accept nothing but the exact text this type writes.
    pub fn from_error(error: &ProviderError) -> Option<Self> {
        let ProviderError::Failed(text) = error else {
            return None;
        };
        let mut parts = text.split('/');
        let refusal = Self {
            reason: RefusalReason::from_code(parts.next()?)?,
            step: parts.next().and_then(RefusalStep::from_code),
            status: parts.next().and_then(|status| status.parse().ok()),
        };
        (refusal.to_string() == *text).then_some(refusal)
    }

    pub fn into_error(self) -> ProviderError {
        ProviderError::failed(self.to_string())
    }
}
