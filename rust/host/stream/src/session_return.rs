//! Devices that come back by themselves after Windows moved the console to another session, held
//! to the account they came back for ([`butterpollo_session::session::session_return`]).
//!
//! The service ends the host at such a move and starts the next one in the new session. The host
//! that ends decides at its goodbye whether a device may come back, and leaves the next one a note.
//! That one refuses the device's launch, or ends its stream and its game, once somebody else is
//! signed in there.
use crate::state::{AppStop, Host, Launch, Session, Shared, app_identity};
use butterpollo_session::{
    session::{
        Role,
        session_return::{Note, Owner, Returned, Switch, comes_back},
    },
    state::device_uuid,
};
use butterpollo_win_io::process::{console_session, own_session_owner, session_owner};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Why a returning device's launch is refused; its next one is one somebody pressed. The answer
/// names it (`rubylight_protocol::session_switch::OTHER_ACCOUNT`), beside these words for a
/// client that doesn't read the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtherAccount;

impl std::fmt::Display for OtherAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Somebody else is signed in to Windows now. Start the game again if you want to stream there.",
        )
    }
}

impl std::error::Error for OtherAccount {}

/// Whose session this host runs in, and the note from one host to the next.
pub struct Returns {
    pub(crate) note: Note,
    /// Kept once known, for the session's whole life: at a sign-out Windows no longer tells.
    account: Mutex<Option<String>>,
}

impl Returns {
    pub fn new(directory: &std::path::Path) -> Self {
        Self {
            note: Note::new(directory),
            account: Mutex::default(),
        }
    }
    fn account(&self) -> MutexGuard<'_, Option<String>> {
        self.account.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn remember(&self, owner: &Owner) {
        if let Owner::Account(sid) = owner {
            self.account().get_or_insert_with(|| sid.clone());
        }
    }
    /// The Windows account SID remembered for this session, if any.
    pub fn remembered_account(&self) -> Option<String> {
        self.account().clone()
    }
}

/// Whether a Windows session switch is currently in progress.
pub fn switching() -> bool {
    butterpollo_session::session::session_switching()
        || butterpollo_win_io::process::console_moved_on()
}

/// What a stream that ends hears about a Windows session switch, `switching` when one is under
/// way. A device that may come back is noted for the next host.
pub fn goodbye(h: &Host, s: &Session, switching: bool) -> Switch {
    if !switching || !s.launch.asks_about_session_switch() {
        return Switch::No;
    }
    if h.session_return.account().is_none() {
        h.session_return.remember(&own_session_owner());
    }
    goodbye_to(h, s, &session_owner(console_session()))
}

fn goodbye_to(h: &Host, s: &Session, next: &Owner) -> Switch {
    // During an intentional "Switch user", only the requesting device may come back onto the
    // Windows sign-in screen; every other device stays away so the previous person's device
    // cannot return to Winlogon.
    let uptime = butterpollo_win_io::process::boot_uptime_secs();
    if let Some(switch) = h.session_return.note.active_switch_at(uptime) {
        let allowed =
            s.launch.guest().is_none() && switch.allows_device(device_uuid(&s.launch.client.uuid));
        tracing::info!(
            client = %s.launch.client.name,
            allowed,
            "Windows moved to the sign-in screen for an intentional user switch"
        );
        return if allowed {
            Switch::ComesBack
        } else {
            Switch::StaysAway
        };
    }
    let returned = s.launch.returned();
    // A stream that came back a moment ago did so for a device in use.
    let last_input = s
        .last_input()
        .or_else(|| returned.is_some().then(|| s.launch.created.elapsed()));
    let before = match returned {
        Some(Returned(account)) => account,
        None => h.session_return.account().clone(),
    };
    let before = before.as_deref();
    // A guest's place ends with this host.
    let back = s.launch.guest().is_none() && comes_back(before, next, last_input);
    tracing::info!(
        client = %s.launch.client.name,
        next = next.kind(before),
        used_ago = ?last_input,
        back,
        "Windows moved to another session"
    );
    if !back {
        return Switch::StaysAway;
    }
    if let Err(error) = h
        .session_return
        .note
        .leave(device_uuid(&s.launch.client.uuid), before)
    {
        tracing::warn!(error = %format!("{error:#}"), "no note for the next host; the device stays away");
        return Switch::StaysAway;
    }
    Switch::ComesBack
}

/// Holds the launch of a device that comes back by itself to the account it streamed before.
pub fn bind(h: &Host, launch: &mut Launch) -> Result<(), OtherAccount> {
    hold(h, launch);
    allowed(h, launch)
}

fn hold(h: &Host, launch: &mut Launch) {
    if launch.role != Role::Stream {
        return;
    }
    // A device's second screen comes back with the first.
    let note = &h.session_return.note;
    let returned = note.returned(device_uuid(&launch.client.uuid));
    // Its game keeps the account, however late the device takes it up again.
    if let Some(returned) = returned.or_else(|| game_held(h, launch)) {
        launch.set_returned(returned);
    }
}

/// Whom the game this launch takes up again is held to, if the same device brought it back.
fn game_held(h: &Host, launch: &Launch) -> Option<Returned> {
    let current = h.current_app.lock().unwrap();
    let game = current.as_ref().filter(|game| game.id == launch.app_id)?;
    let (device, returned) = game.returned.as_ref()?;
    (device == device_uuid(&launch.client.uuid)).then(|| returned.clone())
}

/// What a game keeps of the launch that opens it: the device that came back by itself, and for
/// whom.
pub fn of_game(launch: &Launch) -> Option<(String, Returned)> {
    let device = device_uuid(&launch.client.uuid);
    Some((device.to_owned(), launch.returned()?))
}

/// The newest launch of its device says for whom the running game still waits.
pub fn hold_game(h: &Host, launch: &Launch) {
    if launch.role == Role::Stream
        && let Some(game) = &mut *h.current_app.lock().unwrap()
        && crate::device_access::same_device(&game.owner, &launch.client.uuid)
    {
        game.returned = of_game(launch);
    }
}

/// Whether `device` may open a stream (including WebRTC / browser streams and guest rooms)
/// while an intentional Windows user switch reserves the sign-in screen.
pub fn allow_device(h: &Host, device: &str) -> Result<(), OtherAccount> {
    if !h.session_return.note.has_switch_file() {
        return Ok(());
    }
    allow_device_at(
        h,
        device,
        &own_session_owner(),
        butterpollo_win_io::process::boot_uptime_secs(),
    )
}

fn allow_device_at(h: &Host, device: &str, owner: &Owner, uptime: u64) -> Result<(), OtherAccount> {
    if matches!(owner, Owner::Nobody | Owner::Windows)
        && let Some(switch) = h.session_return.note.active_switch_at(uptime)
        && !switch.allows_device(device_uuid(device))
    {
        tracing::info!("another device is switching Windows users; refusing sign-in screen access");
        return Err(OtherAccount);
    }
    Ok(())
}

/// Whether the launch may still show who is signed in now.
pub fn allowed(h: &Host, launch: &Launch) -> Result<(), OtherAccount> {
    if launch.returned().is_none() && !h.session_return.note.has_switch_file() {
        return Ok(());
    }
    allowed_for(h, launch, &own_session_owner())
}

fn allowed_for(h: &Host, launch: &Launch, owner: &Owner) -> Result<(), OtherAccount> {
    allow_device_at(
        h,
        &launch.client.uuid,
        owner,
        butterpollo_win_io::process::boot_uptime_secs(),
    )?;
    if !launch.returned().is_some_and(|r| r.ends_for(owner)) {
        return Ok(());
    }
    tracing::info!(client = %launch.client.name, "somebody else is signed in; the device does not come back by itself");
    // Not for its second screen: the first one's own try may still be under way.
    h.session_return.note.clear(&launch.client.uuid);
    Err(OtherAccount)
}

/// Whether [`watch`] has something to look for: a stream to remember the account for, or a stream
/// or game that came back by itself.
pub fn watches(h: &Host) -> bool {
    let unknown = h.session_return.account().is_none();
    let sessions = h.sessions.lock().unwrap();
    let launches = sessions
        .active
        .values()
        .map(|s| &s.launch)
        .chain(sessions.pending.values());
    let mut launches = launches.filter(|launch| {
        launch.returned().is_some() || unknown && launch.asks_about_session_switch()
    });
    let streams = launches.next().is_some();
    drop(launches);
    drop(sessions);
    streams
        || h.session_return.note.has_switch_file()
        || h.current_app
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|app| app.returned.is_some() || app.deferred_sid.is_some())
}

/// Looks who is signed in, about once a second.
pub fn watch(h: &Shared) {
    watch_for_at(
        h,
        &own_session_owner(),
        butterpollo_win_io::process::boot_uptime_secs(),
    );
}

#[cfg(test)]
fn watch_for(h: &Host, owner: &Owner) {
    watch_for_at(h, owner, butterpollo_win_io::process::boot_uptime_secs());
}

fn watch_for_at(h: &Host, owner: &Owner, uptime: u64) {
    h.session_return.remember(owner);
    // An intentional user switch ends once a real Windows account signs in, on a PC restart
    // (`rebooted == true`), or after five monotonic minutes without sign-in.
    if matches!(owner, Owner::Account(_)) && h.session_return.note.has_switch_file() {
        h.session_return.note.clear_switch();
    } else if matches!(owner, Owner::Nobody | Owner::Windows)
        && let Some((_, rebooted)) = h.session_return.note.take_ended_switch_at(uptime)
    {
        if !rebooted {
            tracing::info!("intentional user switch expired after five minutes without sign-in");
            h.warnings.event(
                "user_switch_expired",
                crate::user_switch::EXPIRED_TEXT,
                std::time::Duration::from_secs(300),
            );
            let canceled = h.sessions.lock().unwrap().stop_host_streams();
            drop(canceled);
        } else {
            tracing::info!("cleared stale intentional user switch note after PC restart");
        }
    }
    let ends = |launch: &Launch| launch.returned().is_some_and(|r| r.ends_for(owner));
    let (ended, canceled) = {
        let mut sessions = h.sessions.lock().unwrap();
        let running = sessions.active.values().filter(|s| !s.stopping());
        let ended: Vec<_> = running
            .map(|s| &s.launch)
            .chain(sessions.pending.values())
            .filter(|launch| ends(launch))
            .map(|launch| launch.id.clone())
            .collect();
        let stopped = ended.iter().flat_map(|id| sessions.request_stop(Some(id)));
        let canceled: Vec<_> = stopped.collect();
        (ended, canceled)
    };
    drop(canceled);
    // The note stays: a device whose launch ends before its first picture tries again by itself,
    // and only a refusal ends that.
    if !ended.is_empty() {
        tracing::info!(
            streams = ended.len(),
            "somebody else signed in; the streams that came back by themselves end"
        );
    }
    let game = |h: &Host| {
        let app = h.current_app.lock().unwrap();
        app.as_ref()
            .filter(|app| app.waits_for_another(owner))
            .map(app_identity)
    };
    if game(h).is_some() {
        let _transition = h.launch_transition.lock().unwrap();
        // Read again: a launch may have taken its place meanwhile.
        if let Some(game) = game(h) {
            h.stop_app_if(AppStop::OtherAccount, Some(game));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::RunningApp;
    use crate::state::test_support::Fixture;
    use butterpollo_session::{
        session::SESSION_SWITCH_TERMINATION,
        state::{App, Client},
    };
    use rubylight_wire::input::Input;
    use std::{sync::Arc, time::Instant};

    const ANN: &str = "S-1-5-21-1";
    const BOB: &str = "S-1-5-21-2";
    /// What every client hears at an ordinary end.
    const QUIET: u32 = 0x8003_0023;

    fn account(sid: &str) -> Owner {
        Owner::Account(sid.into())
    }

    fn tv() -> Client {
        Client {
            name: "TV".into(),
            cert: String::new(),
            uuid: "tv".into(),
            perm: u32::MAX,
            enabled: true,
            extra: Default::default(),
        }
    }

    /// A stream of a device that asks about session switches and came back for `returned`.
    fn stream(f: &Fixture, returned: Option<Option<&str>>) -> Arc<Session> {
        let mut launch = f.launch(tv(), Role::Stream);
        launch.options.extensions.session_switch = true;
        if let Some(account) = returned {
            launch.set_returned(Returned(account.map(Into::into)));
        }
        let session = Session::new(launch, Default::default());
        let mut sessions = f.host.sessions.lock().unwrap();
        sessions
            .active
            .insert(session.launch.id.clone(), session.clone());
        session
    }

    fn used(session: &Session) {
        session.note_input(&Input::Relative { x: 1, y: 0 }, Instant::now());
    }

    /// The game `session` started, which waits for somebody to sign in.
    fn waiting_game(f: &Fixture, session: &Session) {
        let app: App = serde_json::from_value(serde_json::json!({"name":"Game"})).unwrap();
        let mut running = RunningApp::with_environment(&app, Default::default()).unwrap();
        running.owner = session.launch.client.uuid.clone();
        running.returned = of_game(&session.launch);
        running.deferred = Some((app, Default::default()));
        *f.host.current_app.lock().unwrap() = Some(running);
    }

    fn starts_for(f: &Fixture, owner: Owner) -> bool {
        let mut app = f.host.current_app.lock().unwrap();
        app.as_mut().is_some_and(|app| {
            app.look_for_sign_in_now();
            app.take_ready_deferred(|| owner).is_some()
        })
    }

    #[test]
    fn a_returned_stream_and_its_waiting_game_end_when_somebody_else_signs_in() {
        for returned in [Some(ANN), None] {
            let f = Fixture::new();
            let session = stream(&f, Some(returned));
            waiting_game(&f, &session);
            for nobody in [Owner::Nobody, Owner::Windows, Owner::Unknown] {
                watch_for(&f.host, &nobody);
                assert!(!session.stopping(), "{nobody:?}");
            }
            // The game's own look can come first.
            assert!(!starts_for(&f, account(BOB)));

            watch_for(&f.host, &account(BOB));
            assert!(session.stopping());
            assert_eq!(session.termination_reason(), QUIET);
            assert!(f.host.current_app.lock().unwrap().is_none());
        }
    }

    /// `client`'s next launch of the running game, held to whom it came back for.
    fn next_launch(f: &Fixture, client: Client) -> Launch {
        let mut launch = f.launch(client, Role::Stream);
        if let Some(game) = &*f.host.current_app.lock().unwrap() {
            launch.app_id = game.id;
        }
        hold(&f.host, &mut launch);
        launch
    }

    fn ann() -> Option<Returned> {
        Some(Returned(Some(ANN.into())))
    }

    #[test]
    fn a_waiting_game_stays_with_its_account_however_its_device_takes_it_up() {
        let f = Fixture::new();
        waiting_game(&f, &stream(&f, Some(Some(ANN))));
        // Long after the note: a dropped connection, and the same device's second screen.
        for client in [tv(), tv().second_screen()] {
            let launch = next_launch(&f, client);
            assert_eq!(launch.returned(), ann(), "{}", launch.client.uuid);
            hold_game(&f.host, &launch);
            assert!(!starts_for(&f, account(BOB)));
        }
        // Somebody who takes the game over on another device pressed something.
        let mut phone = tv();
        phone.uuid = "phone".into();
        f.host.current_app.lock().unwrap().as_mut().unwrap().owner = phone.uuid.clone();
        let launch = next_launch(&f, phone);
        assert_eq!(launch.returned(), None);
        hold_game(&f.host, &launch);
        assert!(starts_for(&f, account(BOB)));
    }

    #[test]
    fn a_launch_ended_before_its_picture_is_refused_when_the_device_tries_again() {
        let f = Fixture::new();
        f.host.session_return.note.leave("tv", Some(ANN)).unwrap();
        let launch = next_launch(&f, tv());
        let sessions = &f.host.sessions;
        let id = launch.id.clone();
        sessions.lock().unwrap().pending.insert(id, launch);
        watch_for(&f.host, &account(BOB));
        assert!(sessions.lock().unwrap().pending.is_empty());

        let refused = |client| {
            let launch = next_launch(&f, client);
            allowed_for(&f.host, &launch, &account(BOB)).is_err()
        };
        // The second screen's refusal leaves the first one's try bound.
        assert!(refused(tv().second_screen()));
        assert!(refused(tv()));
        assert!(!refused(tv()), "somebody pressed");
    }

    #[test]
    fn a_returned_stream_and_its_game_go_on_in_their_own_account() {
        let f = Fixture::new();
        let session = stream(&f, Some(Some(ANN)));
        waiting_game(&f, &session);
        watch_for(&f.host, &account(ANN));
        assert!(!session.stopping());
        assert!(starts_for(&f, account(ANN)));
    }

    #[test]
    fn a_stream_somebody_started_goes_on_whoever_signs_in() {
        let f = Fixture::new();
        let session = stream(&f, None);
        waiting_game(&f, &session);
        watch_for(&f.host, &account(BOB));
        assert!(!session.stopping());
        assert!(starts_for(&f, account(BOB)));
    }

    #[test]
    fn a_deferred_launch_bound_to_a_sid_never_starts_under_another_windows_user() {
        let f = Fixture::new();
        let session = stream(&f, None);
        waiting_game(&f, &session);
        {
            let mut app = f.host.current_app.lock().unwrap();
            app.as_mut().unwrap().deferred_sid = Some(ANN.into());
        }
        assert!(watches(&f.host));
        // Nobody / Windows own account still wait.
        for nobody in [Owner::Nobody, Owner::Windows, Owner::Unknown] {
            watch_for(&f.host, &nobody);
            assert!(f.host.current_app.lock().unwrap().is_some(), "{nobody:?}");
        }
        // Bob signing in must not start Ann's deferred launch.
        assert!(!starts_for(&f, account(BOB)));
        // And `watch_for` stops the waiting game with OtherAccount.
        watch_for(&f.host, &account(BOB));
        assert!(f.host.current_app.lock().unwrap().is_none());

        // Ann signing in DOES start Ann's deferred launch.
        waiting_game(&f, &session);
        {
            let mut app = f.host.current_app.lock().unwrap();
            app.as_mut().unwrap().deferred_sid = Some(ANN.into());
        }
        assert_eq!(
            f.host
                .current_app
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .deferred_expected_sid()
                .as_deref(),
            Some(ANN)
        );
        assert!(starts_for(&f, account(ANN)));
    }

    #[test]
    fn an_intentional_switch_only_lets_the_requesting_device_stream_winlogon_and_expires() {
        let f = Fixture::new();
        let now_uptime = butterpollo_win_io::process::boot_uptime_secs();
        f.host
            .session_return
            .note
            .begin_switch_at("tv", now_uptime)
            .unwrap();
        let tv_session = stream(&f, None);
        let mut phone = tv();
        phone.uuid = "phone".into();
        let mut phone_launch = f.launch(phone.clone(), Role::Stream);
        phone_launch.options.extensions.session_switch = true;
        let phone_session = Session::new(phone_launch.clone(), Default::default());
        used(&tv_session);
        used(&phone_session);

        // On goodbye, only `tv` comes back; `phone` stays away.
        assert_eq!(
            goodbye_to(&f.host, &tv_session, &Owner::Nobody),
            Switch::ComesBack
        );
        assert_eq!(
            goodbye_to(&f.host, &phone_session, &Owner::Nobody),
            Switch::StaysAway
        );

        // At Winlogon, `tv` is allowed and `phone` (both Moonlight and WebRTC `allow_device`) is refused.
        let tv_launch = f.launch(tv(), Role::Stream);
        assert!(allowed_for(&f.host, &tv_launch, &Owner::Nobody).is_ok());
        assert!(allow_device_at(&f.host, "tv", &Owner::Nobody, now_uptime).is_ok());
        assert_eq!(
            allowed_for(&f.host, &phone_launch, &Owner::Nobody),
            Err(OtherAccount)
        );
        assert_eq!(
            allow_device_at(&f.host, "phone", &Owner::Nobody, now_uptime),
            Err(OtherAccount)
        );

        // Once a user signs in, the switch note is cleared.
        watch_for_at(&f.host, &account(BOB), now_uptime + 10);
        assert!(!f.host.session_return.note.has_switch_file());

        // If nobody signs in within 5 monotonic minutes, the expired switch stops the Winlogon
        // stream and raises the plain timeout notice.
        f.host
            .session_return
            .note
            .begin_switch_at("tv", 1_000)
            .unwrap();
        watch_for_at(&f.host, &Owner::Nobody, 1_300);
        assert!(!f.host.session_return.note.has_switch_file());
        assert!(tv_session.stopping());
        assert!(
            f.host
                .warnings
                .snapshot()
                .iter()
                .any(|w| w.code == "user_switch_expired")
        );

        // A PC restart (uptime < boot_uptime_s) silently clears the stale switch file.
        let f2 = Fixture::new();
        f2.host
            .session_return
            .note
            .begin_switch_at("tv", 5_000)
            .unwrap();
        watch_for_at(&f2.host, &Owner::Nobody, 12);
        assert!(!f2.host.session_return.note.has_switch_file());
        assert!(f2.host.warnings.snapshot().is_empty());
    }

    #[test]
    fn a_game_waits_while_an_account_of_windows_own_is_signed_in() {
        let f = Fixture::new();
        let session = stream(&f, None);
        for owner in [Owner::Windows, Owner::Nobody, Owner::Unknown] {
            waiting_game(&f, &session);
            assert!(!starts_for(&f, owner));
        }
        waiting_game(&f, &session);
        assert!(starts_for(&f, account(ANN)));
    }

    #[test]
    fn a_launch_is_bound_by_the_note_for_its_own_device_until_it_is_refused() {
        let f = Fixture::new();
        let client = tv();
        let note = &f.host.session_return.note;
        let mut launch = f.launch(client.clone(), Role::Stream);
        note.leave("another-device", Some(ANN)).unwrap();
        bind(&f.host, &mut launch).unwrap();
        assert_eq!(launch.returned(), None);
        assert!(allowed_for(&f.host, &launch, &account(BOB)).is_ok());

        note.leave(&client.uuid, Some(ANN)).unwrap();
        let _ = bind(&f.host, &mut launch);
        assert_eq!(launch.returned(), Some(Returned(Some(ANN.into()))));
        for owner in [Owner::Nobody, Owner::Windows, account(ANN)] {
            assert!(allowed_for(&f.host, &launch, &owner).is_ok(), "{owner:?}");
        }
        assert_eq!(
            allowed_for(&f.host, &launch, &account(BOB)),
            Err(OtherAccount)
        );
        // The next press is an ordinary start.
        let mut launch = f.launch(client, Role::Stream);
        bind(&f.host, &mut launch).unwrap();
        assert_eq!(launch.returned(), None);
    }

    #[test]
    fn the_goodbye_names_the_switch_only_to_a_device_that_may_come_back() {
        let f = Fixture::new();
        let returns = &f.host.session_return;
        let session = stream(&f, None);
        let device = &session.launch.client.uuid;
        returns.remember(&account(ANN));
        returns.remember(&account(BOB));
        let told = |session: &Session, next: Owner| {
            session.termination_reason_when(goodbye_to(&f.host, session, &next))
        };
        assert_eq!(told(&session, Owner::Nobody), QUIET, "never used");
        used(&session);
        assert_eq!(told(&session, account(BOB)), QUIET);
        assert_eq!(returns.note.returned(device), None);
        assert_eq!(goodbye(&f.host, &session, false), Switch::No);

        for next in [Owner::Nobody, Owner::Windows, account(ANN)] {
            returns.note.clear(device);
            assert_eq!(told(&session, next), SESSION_SWITCH_TERMINATION);
            let ann = Some(Returned(Some(ANN.into())));
            assert_eq!(returns.note.returned(device), ann);
        }
        // On the way back it is held to the account it came from, not to this host's.
        let back = stream(&f, Some(Some(BOB)));
        assert_eq!(told(&back, account(ANN)), QUIET);
        assert_eq!(told(&back, account(BOB)), SESSION_SWITCH_TERMINATION);
    }

    #[test]
    fn a_returning_second_screen_is_bound_through_its_device_note() {
        let f = Fixture::new();
        let second = tv().second_screen();
        let mut launch = f.launch(second.clone(), Role::Stream);
        launch.options.extensions.session_switch = true;
        let session = Session::new(launch, Default::default());
        used(&session);
        f.host.session_return.remember(&account(ANN));
        assert_eq!(
            goodbye_to(&f.host, &session, &account(ANN)),
            Switch::ComesBack
        );
        assert_eq!(
            next_launch(&f, second).returned(),
            ann(),
            "the second screen comes back under its device's note"
        );
    }

    #[test]
    fn who_is_signed_in_is_asked_only_while_it_matters() {
        let f = Fixture::new();
        assert!(!watches(&f.host));
        let session = stream(&f, None);
        assert!(watches(&f.host), "whose stream is it?");
        watch_for(&f.host, &account(ANN));
        assert!(!watches(&f.host));
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .remove(&session.launch.id);
        stream(&f, Some(Some(ANN)));
        assert!(watches(&f.host));
    }
}
