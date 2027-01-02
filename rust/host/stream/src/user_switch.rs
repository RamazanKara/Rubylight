//! Intentional "Switch user" to Windows' own sign-in screen (one person at a time).
//!
//! Disconnects the active physical console session via `WTSDisconnectSession` so the current
//! user stays signed in with all their open apps and games untouched, while the requesting
//! device sees and controls Windows' sign-in screen for up to five monotonic minutes
//! (`SWITCH_LIFE`). Never stores or asks for a Windows password and never calls
//! `WTSConnectSessionW`.
use crate::state::Shared;
use anyhow::Result;
use butterpollo_session::{
    session::session_return::{IntentionalSwitch, Owner, SWITCH_LIFE},
    state::device_uuid,
};
use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Plain confirmation text shared by Nightjar and the console.
pub const CONFIRM_TEXT: &str = "Open apps and games stay open in this Windows account. Windows' sign-in screen will open so another account can sign in with its Windows password or PIN.";
/// Plain message returned when Switch user is accepted.
pub const ACCEPTED_TEXT: &str = "Opening Windows' sign-in screen. Sign in with the next account's password or PIN within five minutes.";
/// Plain notice shown if nobody signs in within five minutes.
pub const EXPIRED_TEXT: &str =
    "Nobody signed in within five minutes. The PC is back on the normal sign-in screen.";

/// Off until the switch was seen with two accounts on a real Windows: every caller, the console
/// too, is told that it is not available. Advertise `feature::SWITCH_USER` together with this.
#[cfg(not(any(test, feature = "test-support")))]
const ENABLED: bool = false;

/// How long the PC desk must have had no local input before a non-streaming remote caller
/// may disconnect the console to the sign-in screen.
const DESK_IDLE_GRACE_SECS: u32 = 60;
/// Short cache for user-token desk idle queries so status polling does not spawn helpers rapidly.
const DESK_IDLE_CACHE: Duration = Duration::from_secs(2);
/// Maximum wait for active stream threads to send goodbye and release display leases before
/// restoring displays and calling `WTSDisconnectSession`.
const STREAM_DRAIN_WAIT: Duration = Duration::from_secs(2);

/// Who is asking to switch Windows users and what rights they hold.
#[derive(Clone, Copy, Debug)]
pub struct Caller<'a> {
    /// Device UUID for paired Native API callers; `None` for the web console.
    pub device: Option<&'a str>,
    pub has_launch: bool,
    pub has_host_control: bool,
    pub is_guest: bool,
    /// `true` when called from a browser on this PC itself (local console).
    pub local_console: bool,
}

/// Platform hook for Fast User Switching availability, desk idle time, session owner,
/// monotonic boot uptime, and `WTSDisconnectSession`.
pub trait Backend: Send + Sync {
    /// Why Switch user cannot be offered on this PC, or `None` when available.
    fn unavailable(&self) -> Option<String>;
    /// Disconnects the physical console session to Windows' sign-in screen.
    fn disconnect_to_signin(&self) -> Result<()>;
    /// Seconds since the signed-in user's last local input at the PC, queried as that user.
    /// `None` is treated as fail-closed ("Someone is using this PC right now.").
    fn desk_idle_seconds(&self) -> Option<u32> {
        None
    }
    /// Current console session owner (`Owner::Account(_)` required to switch).
    fn session_owner(&self) -> Owner {
        butterpollo_win_io::process::own_session_owner()
    }
    /// Monotonic seconds since this PC booted (immune to NTP jumps, resets on reboot).
    fn boot_uptime_secs(&self) -> u64 {
        butterpollo_win_io::process::boot_uptime_secs()
    }
}

#[cfg(not(any(test, feature = "test-support")))]
struct Native;
#[cfg(not(any(test, feature = "test-support")))]
impl Backend for Native {
    fn unavailable(&self) -> Option<String> {
        if !ENABLED {
            return Some("This version cannot switch the Windows user yet.".into());
        }
        butterpollo_win_io::process::fast_user_switching_unavailable()
    }
    fn disconnect_to_signin(&self) -> Result<()> {
        butterpollo_win_io::process::disconnect_console_to_signin()
    }
    fn desk_idle_seconds(&self) -> Option<u32> {
        crate::wake::user_idle_seconds()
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
    /// Set once `trigger` disconnects the console so `stop_app_for_shutdown` detaches the
    /// running app and its `game_settings` swap instead of closing the game.
    switching: AtomicBool,
    idle_cache: Mutex<Option<(Instant, Option<u32>)>>,
}

impl Default for UserSwitch {
    fn default() -> Self {
        Self {
            backend: RwLock::new(Arc::new(Native)),
            switching: AtomicBool::new(false),
            idle_cache: Mutex::new(None),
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
    pub fn is_switching(&self) -> bool {
        self.switching.load(Ordering::Acquire)
    }
    fn mark_switching(&self, active: bool) {
        self.switching.store(active, Ordering::Release);
    }
    fn cached_desk_idle(&self) -> Option<u32> {
        if let Ok(guard) = self.idle_cache.lock()
            && let Some((at, value)) = *guard
            && at.elapsed() < DESK_IDLE_CACHE
        {
            return value;
        }
        let value = self.backend().desk_idle_seconds();
        if let Ok(mut guard) = self.idle_cache.lock() {
            *guard = Some((Instant::now(), value));
        }
        value
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_backend(&self, backend: Arc<dyn Backend>) {
        *self.backend.write().unwrap() = backend;
        if let Ok(mut guard) = self.idle_cache.lock() {
            *guard = None;
        }
    }
}

/// Whether `caller_device` currently holds an active video stream (`Role::Stream`) on this host.
fn caller_is_streaming(h: &Shared, caller_device: Option<&str>) -> bool {
    let Some(caller) = caller_device else {
        return false;
    };
    let caller = device_uuid(caller);
    let sessions = h.sessions.lock().unwrap();
    sessions.active.values().any(|s| {
        !s.stopping()
            && s.launch.role == butterpollo_session::session::Role::Stream
            && device_uuid(&s.launch.client.uuid) == caller
    })
}

/// Checks whether Switch user is currently allowed for `caller`. Does not take
/// `launch_transition` so status queries never block.
pub fn check(h: &Shared, caller: Caller<'_>) -> std::result::Result<(), Refusal> {
    if caller.is_guest {
        return Err(Refusal::Forbidden(
            "Guests cannot switch Windows users.".into(),
        ));
    }
    if !caller.has_launch {
        return Err(Refusal::Forbidden(
            "This device needs permission to launch apps and Host control to switch Windows users."
                .into(),
        ));
    }
    if !caller.has_host_control {
        return Err(Refusal::Forbidden(
            "This device does not have permission to switch Windows users. Turn on Host control for it in the Rubylight console."
                .into(),
        ));
    }
    let backend = h.user_switch.backend();
    if let Some(reason) = backend.unavailable() {
        return Err(Refusal::Unavailable(reason));
    }
    let uptime = backend.boot_uptime_secs();
    if h.user_switch.is_switching() || h.session_return.note.active_switch_at(uptime).is_some() {
        return Err(Refusal::Busy(
            "A user switch is already in progress.".into(),
        ));
    }
    if !matches!(backend.session_owner(), Owner::Account(_)) {
        return Err(Refusal::Busy(
            "Windows is already on the sign-in screen.".into(),
        ));
    }
    if crate::power_action::streaming(h, caller.device).is_some() {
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
            "A browser stream is active on this PC right now.".into(),
        ));
    }
    if h.controller_sessions.in_use_by_other(caller.device) {
        return Err(Refusal::Busy(
            "Another device is connected to this PC right now.".into(),
        ));
    }
    if crate::updater::installing(h) {
        return Err(Refusal::Busy(
            "Rubylight is installing an update. Try again in a moment.".into(),
        ));
    }
    // When triggered remotely (Nightjar start page without an active stream, or a remote
    // console browser), require verified local desk idle >= 60 s; unknown fails closed.
    let remote_non_streaming = !caller.local_console && !caller_is_streaming(h, caller.device);
    if remote_non_streaming {
        match h.user_switch.cached_desk_idle() {
            Some(idle) if idle >= DESK_IDLE_GRACE_SECS => {}
            _ => {
                return Err(Refusal::Busy("Someone is using this PC right now.".into()));
            }
        }
    }
    Ok(())
}

/// Validates permissions and busy state under `h.launch_transition`, writes the exclusive
/// five-minute monotonic `IntentionalSwitch` note, stops active streams, restores displays,
/// virtual displays, monitor arrangement, audio, and virtual controllers BEFORE disconnecting,
/// clears `session.json` (never counts as a crash), marks shutdown as a user switch so the
/// running game and its journaled `game_settings` swap stay alive, and disconnects the console
/// to Windows' sign-in screen.
pub fn trigger(h: &Shared, caller: Caller<'_>) -> std::result::Result<IntentionalSwitch, Refusal> {
    let _gate = h.launch_transition.try_lock().map_err(|_| {
        Refusal::Busy(
            "Another session change is already in progress. Try again in a moment.".into(),
        )
    })?;
    check(h, caller)?;
    let backend = h.user_switch.backend();
    let uptime = backend.boot_uptime_secs();
    let initiator = caller.device.map(device_uuid).unwrap_or("");
    let switch = h
        .session_return
        .note
        .begin_switch_at(initiator, uptime)
        .map_err(|error| {
            Refusal::Unavailable(format!(
                "Could not prepare the Windows user switch: {error:#}"
            ))
        })?;
    // Notify active streams that a Windows session switch is under way so the requesting
    // device hears `Switch::ComesBack` and every other device hears `Switch::StaysAway`.
    butterpollo_session::session::note_session_switch();
    let canceled = h.sessions.lock().unwrap().request_stop(None);
    drop(canceled);
    // Give active stream threads a short bound to send goodbye and release capture/display
    // leases while this session still owns the physical console.
    #[cfg(not(test))]
    {
        let deadline = Instant::now() + STREAM_DRAIN_WAIT;
        while !h.sessions.lock().unwrap().idle() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(test)]
    let _ = STREAM_DRAIN_WAIT;

    // Restore displays, virtual displays, monitor arrangement, audio defaults, and virtual
    // controllers BEFORE `WTSDisconnectSession` while this session still owns the console.
    h.release_displays_for_shutdown();
    h.controller_sessions.unplug_all();
    #[cfg(not(test))]
    butterpollo_win_io::input::remove_virtual_devices_at_host_end(Duration::from_secs(2));

    // Clear the session journal so ApolloService's restart into Winlogon never reports this
    // intentional switch as a crash or lost session.
    h.with_session(|machine, _, now| machine.reset(now));
    h.session_flush();

    // Prepare the running app BEFORE asking Windows to disconnect (still under `_gate`):
    // record live PIDs, clear `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and flush the
    // `game_settings` journal so even an immediate/early service kill leaves the game alive.
    if let Some(app) = h.current_app.lock().unwrap().as_mut() {
        app.prepare_detach_for_user_switch();
    }

    h.user_switch.mark_switching(true);
    if let Err(error) = backend.disconnect_to_signin() {
        h.user_switch.mark_switching(false);
        butterpollo_session::session::clear_session_switch();
        h.session_return.note.clear_switch();
        if let Some(app) = h.current_app.lock().unwrap().as_ref() {
            app.rearm_job_after_failed_switch();
        }
        return Err(Refusal::Unavailable(format!(
            "Windows refused to open the sign-in screen ({error:#}). Your stream ended and monitors and sound are back on the PC; open apps stayed running."
        )));
    }
    // Release `current_app` immediately (still under `_gate`) so close-on-disconnect
    // (`terminate_on_pause` + `close_delay = 0`) or housekeeping cannot stop the game before
    // `ApolloService` shuts this host down.
    if let Some(mut app) = h.current_app.lock().unwrap().take() {
        app.detach_for_user_switch();
        drop(app);
    }
    h.notes.end_launch();
    h.curtain.end_app();
    tracing::info!(
        initiator = if initiator.is_empty() {
            "console"
        } else {
            "device"
        },
        expires_in_s = SWITCH_LIFE.as_secs(),
        "intentional Windows user switch requested"
    );
    Ok(switch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::{session::Role, state::PrepCommand};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const USER_A: &str = "S-1-5-21-1001";

    struct FakeBackend {
        unavailable: Option<String>,
        desk_idle: Option<u32>,
        owner: Owner,
        uptime: u64,
        disconnects: AtomicUsize,
        fail_disconnect: bool,
    }
    impl FakeBackend {
        fn raw() -> Self {
            Self {
                unavailable: None,
                desk_idle: Some(120),
                owner: Owner::Account(USER_A.into()),
                uptime: 500,
                disconnects: AtomicUsize::new(0),
                fail_disconnect: false,
            }
        }
        fn ready() -> Arc<Self> {
            Arc::new(Self::raw())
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
        fn session_owner(&self) -> Owner {
            self.owner.clone()
        }
        fn boot_uptime_secs(&self) -> u64 {
            self.uptime
        }
    }

    fn device_caller(uuid: &str) -> Caller<'_> {
        Caller {
            device: Some(uuid),
            has_launch: true,
            has_host_control: true,
            is_guest: false,
            local_console: false,
        }
    }

    #[test]
    fn switch_user_checks_rights_policy_busy_desk_idle_winlogon_and_duplicate() {
        let f = Fixture::new();
        let backend = FakeBackend::ready();
        f.host.user_switch.use_backend(backend.clone());

        // Distinct truthful forbidden messages for guest, missing launch, missing host control.
        assert!(matches!(
            check(&f.host, Caller { is_guest: true, ..device_caller("tv") }),
            Err(Refusal::Forbidden(m)) if m.contains("Guests")
        ));
        assert!(matches!(
            check(&f.host, Caller { has_launch: false, ..device_caller("tv") }),
            Err(Refusal::Forbidden(m)) if m.contains("launch apps")
        ));
        assert!(matches!(
            check(&f.host, Caller { has_host_control: false, ..device_caller("tv") }),
            Err(Refusal::Forbidden(m)) if m.contains("Host control")
        ));

        // Unknown desk idle (`None`) fails closed ("Someone is using this PC right now.").
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            desk_idle: None,
            ..FakeBackend::raw()
        }));
        assert!(matches!(
            check(&f.host, device_caller("tv")),
            Err(Refusal::Busy(m)) if m.contains("using this PC")
        ));

        // Already at Winlogon (`Owner::Nobody`): refused.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            owner: Owner::Nobody,
            ..FakeBackend::raw()
        }));
        assert!(matches!(
            check(&f.host, device_caller("tv")),
            Err(Refusal::Busy(m)) if m.contains("sign-in screen")
        ));

        // Policy disabled: not offered, with reason.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            unavailable: Some(
                "Fast User Switching is turned off by a Windows policy on this PC.".into(),
            ),
            ..FakeBackend::raw()
        }));
        assert!(matches!(
            check(&f.host, device_caller("tv")),
            Err(Refusal::Unavailable(m)) if m.contains("policy")
        ));

        // Refused while another device streams.
        f.host.user_switch.use_backend(backend.clone());
        let mut other = f.client(u32::MAX);
        other.uuid = "other-device".into();
        let _other_stream = f.session(other, Role::Stream);
        assert!(matches!(
            trigger(&f.host, device_caller("tv")),
            Err(Refusal::Busy(m)) if m.contains("Someone else")
        ));
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 0);
        f.host.sessions.lock().unwrap().active.clear();

        // Refused while a switch is already active.
        f.host
            .session_return
            .note
            .begin_switch_at("other-device", 500)
            .unwrap();
        assert!(matches!(
            check(&f.host, device_caller("tv")),
            Err(Refusal::Busy(m)) if m.contains("already in progress")
        ));
        f.host.session_return.note.clear_switch();

        // Non-Stream roles (InputOnly / RemoteMonitor) do NOT skip the desk-idle guard.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            desk_idle: Some(5),
            ..FakeBackend::raw()
        }));
        for role in [Role::InputOnly, Role::RemoteMonitor] {
            let mut tv = f.client(u32::MAX);
            tv.uuid = "tv".into();
            let _non_stream = f.session(tv, role);
            assert!(
                matches!(
                    check(&f.host, device_caller("tv")),
                    Err(Refusal::Busy(m)) if m.contains("using this PC")
                ),
                "{role:?} must not skip desk-idle guard"
            );
            f.host.sessions.lock().unwrap().active.clear();
        }
    }

    #[test]
    fn failed_disconnect_clears_session_switching_keeps_app_and_explains_state() {
        let f = Fixture::new();
        let backend = Arc::new(FakeBackend {
            fail_disconnect: true,
            ..FakeBackend::raw()
        });
        f.host.user_switch.use_backend(backend.clone());
        let app: butterpollo_session::state::App =
            serde_json::from_value(json!({"name": "StillOpen"})).unwrap();
        *f.host.current_app.lock().unwrap() =
            Some(crate::process::RunningApp::with_environment(&app, Default::default()).unwrap());

        let err = trigger(&f.host, device_caller("tv")).unwrap_err();
        let Refusal::Unavailable(msg) = err else {
            panic!("expected Unavailable, got {err:?}");
        };
        assert!(msg.contains("stream ended"), "{msg}");
        assert!(msg.contains("monitors and sound are back"), "{msg}");
        assert!(!butterpollo_session::session::session_switching());
        assert!(!f.host.user_switch.is_switching());
        assert!(!f.host.session_return.note.has_switch_file());
        assert!(
            f.host.current_app.lock().unwrap().is_some(),
            "running app stays intact on failed disconnect"
        );
    }

    #[test]
    fn intentional_switch_shutdown_keeps_game_and_settings_swap_alive_without_undo() {
        let f = Fixture::new();
        let backend = FakeBackend::ready();
        f.host.user_switch.use_backend(backend.clone());

        // Create a real game settings file and swap under USER_A, plus an undo command that
        // writes a marker file if it ever runs.
        let game_dir = f.host.directory.join("game-dir");
        std::fs::create_dir_all(&game_dir).unwrap();
        let settings_file = game_dir.join("settings.ini");
        std::fs::write(&settings_file, "pc-original").unwrap();
        let undo_marker = f.host.directory.join("undo-ran.txt");
        let undo_cmd = if cfg!(windows) {
            format!("cmd /c echo ran > \"{}\"", undo_marker.display())
        } else {
            format!("touch \"{}\"", undo_marker.display())
        };
        let mut app: butterpollo_session::state::App = serde_json::from_value(json!({
            "name": "KeepAliveGame",
            "uuid": "keep-alive-1",
            "terminate-on-pause": true,
            "game-settings-files": ["%GameDir%\\settings.ini"]
        }))
        .unwrap();
        app.prep.push(PrepCommand {
            r#do: String::new(),
            undo: undo_cmd,
            elevated: false,
            extra: Default::default(),
        });
        let mut env = std::collections::BTreeMap::new();
        env.insert("GameDir".into(), game_dir.to_string_lossy().into_owned());
        let mut args = std::collections::HashMap::new();
        args.insert("clientUuid".into(), "tv".into());
        args.insert("clientName".into(), "TV".into());

        let swap =
            crate::game_settings::launching_for(&f.host, &app, &args, &env, Some(USER_A), true)
                .unwrap()
                .unwrap();
        std::fs::write(&settings_file, "tv-swapped").unwrap();

        let mut running = crate::process::RunningApp::with_environment(&app, env).unwrap();
        running.set_settings_swap(swap);
        *f.host.current_app.lock().unwrap() = Some(running);

        // Requesting device itself is streaming: trigger succeeds.
        let mut tv = f.client(u32::MAX);
        tv.uuid = "tv".into();
        let tv_stream = f.session(tv, Role::Stream);
        let sw = trigger(&f.host, device_caller("tv")).unwrap();
        assert_eq!(sw.initiator, "tv");
        assert!(tv_stream.stopping());
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 1);
        assert!(
            !f.host
                .directory
                .join(crate::session_control::JOURNAL)
                .exists()
        );
        // `current_app` is ALREADY detached and released inside `trigger`, so close-on-disconnect
        // (`terminate_on_pause` + `close_delay = 0`) cannot kill the game before shutdown.
        assert!(
            f.host.current_app.lock().unwrap().is_none(),
            "current_app must be detached before trigger releases launch_transition"
        );
        assert!(
            !undo_marker.exists(),
            "detaching inside trigger must not run undo commands"
        );

        // Now run the REAL host shutdown app path (`server.rs` calls `stop_app_for_shutdown`).
        f.host
            .stop_app_for_shutdown(Instant::now() + Duration::from_secs(5));

        // 1. Undo command did NOT run.
        assert!(
            !undo_marker.exists(),
            "intentional switch shutdown must not run undo commands"
        );
        // 2. Game settings swap was NOT reverted under the still-running game and stays
        // journaled under USER_A's SID.
        assert_eq!(
            std::fs::read_to_string(&settings_file).unwrap(),
            "tv-swapped",
            "game settings must stay swapped while the game keeps running"
        );
        let journal = butterpollo_session::game_settings::Store::new(
            &f.host.directory,
            crate::game_files::ACCESS,
        )
        .journal()
        .unwrap();
        assert_eq!(journal.swaps.len(), 1);
        assert_eq!(journal.swaps[0].windows_sid.as_deref(), Some(USER_A));

        // 3. When USER_A later returns and the game has ended, Slice 1's recovery puts the
        // PC's original settings back cleanly.
        assert!(!crate::game_settings::retry_for(&f.host, Some(USER_A)));
        assert_eq!(
            std::fs::read_to_string(&settings_file).unwrap(),
            "pc-original"
        );
    }
}
