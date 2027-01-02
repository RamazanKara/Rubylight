//! Intentional "Switch user" to Windows' own sign-in screen (one person at a time).
//!
//! Disconnects the active physical console session via `WTSDisconnectSession` so the current
//! user stays signed in with all their open apps and games untouched, while the requesting
//! device sees and controls Windows' sign-in screen for up to five minutes (`SWITCH_LIFE`).
//! Never stores or asks for a Windows password and never calls `WTSConnectSessionW`.
use crate::state::Shared;
use anyhow::Result;
use butterpollo_session::{
    session::session_return::{IntentionalSwitch, SWITCH_LIFE},
    state::device_uuid,
};
use std::sync::{Arc, RwLock};

/// Plain one-sentence confirmation text shared by Nightjar and the console.
pub const CONFIRM_TEXT: &str = "Your running game and open apps stay open in this Windows account. You will see Windows' sign-in screen to pick another account and sign in with its Windows password or PIN.";
/// Plain message returned when Switch user is accepted.
pub const ACCEPTED_TEXT: &str = "Opening Windows' sign-in screen. Sign in with the next account's password or PIN within five minutes.";
/// Plain notice shown if nobody signs in within five minutes.
pub const EXPIRED_TEXT: &str =
    "Nobody signed in within five minutes. The PC is back on the normal sign-in screen.";

/// How long the PC desk must have had no local input before a non-streaming remote device
/// may disconnect the console to the sign-in screen.
const DESK_IDLE_GRACE_SECS: u32 = 60;

/// Platform hook for Fast User Switching availability, desk idle time, and `WTSDisconnectSession`.
pub trait Backend: Send + Sync {
    /// Why Switch user cannot be offered on this PC, or `None` when available.
    fn unavailable(&self) -> Option<String>;
    /// Disconnects the physical console session to Windows' sign-in screen.
    fn disconnect_to_signin(&self) -> Result<()>;
    /// Seconds since the last local input at the PC, or `None` when unknown.
    fn desk_idle_seconds(&self) -> Option<u32> {
        None
    }
}

#[cfg(not(any(test, feature = "test-support")))]
struct Native;
#[cfg(not(any(test, feature = "test-support")))]
impl Backend for Native {
    fn unavailable(&self) -> Option<String> {
        butterpollo_win_io::process::fast_user_switching_unavailable()
    }
    fn disconnect_to_signin(&self) -> Result<()> {
        butterpollo_win_io::process::disconnect_console_to_signin()
    }
    fn desk_idle_seconds(&self) -> Option<u32> {
        butterpollo_win_io::wake::idle_seconds().ok()
    }
}

/// Tests never disconnect the PC running them: without an explicit fake backend, Switch user
/// reports unavailable and panics if `disconnect_to_signin` is ever reached.
#[cfg(any(test, feature = "test-support"))]
struct Native;
#[cfg(any(test, feature = "test-support"))]
impl Backend for Native {
    fn unavailable(&self) -> Option<String> {
        Some("Switch user is disabled in tests without a fake backend.".into())
    }
    fn disconnect_to_signin(&self) -> Result<()> {
        panic!("a test reached the native disconnect_to_signin")
    }
}

/// Why Switch user was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Forbidden(String),
    Unavailable(String),
    Busy(String),
}

impl Refusal {
    pub fn message(&self) -> &str {
        match self {
            Self::Forbidden(m) | Self::Unavailable(m) | Self::Busy(m) => m,
        }
    }
}

/// Host state for Switch user.
pub struct UserSwitch {
    backend: RwLock<Arc<dyn Backend>>,
}

impl Default for UserSwitch {
    fn default() -> Self {
        Self {
            backend: RwLock::new(Arc::new(Native)),
        }
    }
}

impl UserSwitch {
    pub fn backend(&self) -> Arc<dyn Backend> {
        self.backend.read().unwrap().clone()
    }
    pub fn unavailable(&self) -> Option<String> {
        self.backend().unavailable()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_backend(&self, backend: Arc<dyn Backend>) {
        *self.backend.write().unwrap() = backend;
    }
}

/// Whether `caller_device` currently holds an active stream on this host.
fn caller_is_streaming(h: &Shared, caller_device: Option<&str>) -> bool {
    let Some(caller) = caller_device else {
        return false;
    };
    let caller = device_uuid(caller);
    let sessions = h.sessions.lock().unwrap();
    sessions
        .active
        .values()
        .any(|s| !s.stopping() && device_uuid(&s.launch.client.uuid) == caller)
}

/// Checks whether Switch user is currently allowed for `caller_device` (`None` for the local
/// web console). Does not take `launch_transition` so status queries never block.
pub fn check(
    h: &Shared,
    caller_device: Option<&str>,
    allow_right: bool,
    is_guest: bool,
) -> std::result::Result<(), Refusal> {
    if is_guest || !allow_right {
        return Err(Refusal::Forbidden(
            "This device does not have permission to switch Windows users. Turn on Host control for it in the Rubylight console.".into(),
        ));
    }
    if let Some(reason) = h.user_switch.unavailable() {
        return Err(Refusal::Unavailable(reason));
    }
    if crate::power_action::streaming(h, caller_device).is_some() {
        return Err(Refusal::Busy(
            "Someone else is streaming on this PC right now.".into(),
        ));
    }
    if crate::power_action::open_coop(h).is_some() {
        return Err(Refusal::Busy(
            "A co-op game is running on this PC. End it before switching users.".into(),
        ));
    }
    if h.workstation_busy() {
        return Err(Refusal::Busy(
            "Second desktop is active on this PC. End it before switching users.".into(),
        ));
    }
    if !h.webrtc_links.is_empty() {
        return Err(Refusal::Busy(
            "A guest is connected to this PC right now.".into(),
        ));
    }
    if h.controller_sessions.in_use() {
        return Err(Refusal::Busy(
            "Another device is connected to this PC right now.".into(),
        ));
    }
    if crate::updater::installing(h) {
        return Err(Refusal::Busy(
            "Rubylight is installing an update. Try again in a moment.".into(),
        ));
    }
    // When triggered remotely from Nightjar's start page (not while already streaming), refuse
    // if someone was just using the PC locally at the desk.
    if caller_device.is_some()
        && !caller_is_streaming(h, caller_device)
        && h.user_switch
            .backend()
            .desk_idle_seconds()
            .is_some_and(|idle| idle < DESK_IDLE_GRACE_SECS)
    {
        return Err(Refusal::Busy(
            "Someone is using this PC right now.".into(),
        ));
    }
    Ok(())
}

/// Validates permissions and busy state under `h.launch_transition`, writes the exclusive
/// five-minute `IntentionalSwitch` note (clearing stale auto-return notes), clears
/// `session.json` so the switch never counts as a crash, and disconnects the console session
/// to Windows' sign-in screen without closing any running apps or games.
pub fn trigger(
    h: &Shared,
    caller_device: Option<&str>,
    allow_right: bool,
    is_guest: bool,
) -> std::result::Result<IntentionalSwitch, Refusal> {
    let _gate = h.launch_transition.try_lock().map_err(|_| {
        Refusal::Busy("Another session change is already in progress. Try again in a moment.".into())
    })?;
    check(h, caller_device, allow_right, is_guest)?;
    let initiator = caller_device.map(device_uuid).unwrap_or("");
    let switch = h
        .session_return
        .note
        .begin_switch(initiator)
        .map_err(|error| {
            Refusal::Unavailable(format!(
                "Could not prepare the Windows user switch: {error:#}"
            ))
        })?;
    // Clear the session journal so ApolloService's restart into Winlogon never reports this
    // intentional switch as a crash or lost session. Deliberately keep `current_app` running
    // in the disconnected Windows session so nobody loses unsaved work.
    h.with_session(|machine, _, now| machine.reset(now));
    h.session_flush();
    butterpollo_session::session::note_session_switch();
    if let Err(error) = h.user_switch.backend().disconnect_to_signin() {
        h.session_return.note.clear_switch();
        return Err(Refusal::Unavailable(format!(
            "Windows did not open the sign-in screen: {error:#}"
        )));
    }
    tracing::info!(
        initiator = if initiator.is_empty() { "console" } else { "device" },
        expires_in_s = SWITCH_LIFE.as_secs(),
        "intentional Windows user switch requested"
    );
    Ok(switch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeBackend {
        unavailable: Option<String>,
        desk_idle: Option<u32>,
        disconnects: AtomicUsize,
        fail_disconnect: bool,
    }
    impl FakeBackend {
        fn ready() -> Arc<Self> {
            Arc::new(Self {
                unavailable: None,
                desk_idle: Some(120),
                disconnects: AtomicUsize::new(0),
                fail_disconnect: false,
            })
        }
    }
    impl Backend for FakeBackend {
        fn unavailable(&self) -> Option<String> {
            self.unavailable.clone()
        }
        fn disconnect_to_signin(&self) -> Result<()> {
            self.disconnects.fetch_add(1, Ordering::AcqRel);
            if self.fail_disconnect {
                anyhow::bail!("simulated WTSDisconnectSession failure");
            }
            Ok(())
        }
        fn desk_idle_seconds(&self) -> Option<u32> {
            self.desk_idle
        }
    }

    #[test]
    fn switch_user_checks_rights_policy_busy_and_clears_journal_without_stopping_game() {
        let f = Fixture::new();
        let backend = FakeBackend::ready();
        f.host.user_switch.use_backend(backend.clone());

        // Forbidden for devices without Host control or for guests.
        assert!(matches!(
            check(&f.host, Some("tv"), false, false),
            Err(Refusal::Forbidden(_))
        ));
        assert!(matches!(
            check(&f.host, Some("tv"), true, true),
            Err(Refusal::Forbidden(_))
        ));

        // Refused while another device streams.
        let mut other = f.client(u32::MAX);
        other.uuid = "other-device".into();
        let _other_stream = f.session(other, Role::Stream);
        assert!(matches!(
            trigger(&f.host, Some("tv"), true, false),
            Err(Refusal::Busy(_))
        ));
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 0);
        f.host.sessions.lock().unwrap().active.clear();

        // Refused from start page when someone was just using the PC locally at the desk.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            unavailable: None,
            desk_idle: Some(5),
            disconnects: AtomicUsize::new(0),
            fail_disconnect: false,
        }));
        assert!(matches!(
            check(&f.host, Some("tv"), true, false),
            Err(Refusal::Busy(_))
        ));

        // Policy disabled: not offered, with reason.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            unavailable: Some(
                "Fast User Switching is turned off by a Windows policy on this PC.".into(),
            ),
            desk_idle: Some(120),
            disconnects: AtomicUsize::new(0),
            fail_disconnect: false,
        }));
        assert!(matches!(
            check(&f.host, Some("tv"), true, false),
            Err(Refusal::Unavailable(msg)) if msg.contains("policy")
        ));

        // Ready: allowed while the requesting device itself streams, clears stale returns and
        // session.json, and leaves the running game open in the disconnected session.
        f.host.user_switch.use_backend(backend.clone());
        let mut tv = f.client(u32::MAX);
        tv.uuid = "tv".into();
        let _tv_stream = f.session(tv, Role::Stream);
        let app: butterpollo_session::state::App =
            serde_json::from_value(serde_json::json!({"name": "OpenGame"})).unwrap();
        *f.host.current_app.lock().unwrap() =
            Some(crate::process::RunningApp::with_environment(&app, Default::default()).unwrap());
        f.host
            .session_return
            .note
            .leave("old-device", Some("S-1-5-21-1"))
            .unwrap();

        let sw = trigger(&f.host, Some("tv"), true, false).unwrap();
        assert_eq!(sw.initiator, "tv");
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 1);
        assert!(f.host.session_return.note.returned("old-device").is_none());
        assert!(f.host.session_return.note.active_switch().is_some());
        assert!(
            !f.host.directory.join(crate::session_control::JOURNAL).exists(),
            "intentional switch clears session.json so it never counts as a crash"
        );
        assert!(
            f.host.current_app.lock().unwrap().is_some(),
            "running game must stay open in the disconnected session"
        );
    }
}
