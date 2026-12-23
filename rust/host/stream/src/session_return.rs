//! Devices that come back by themselves after Windows moved the console to another session, held
//! to the account they came back for ([`butterpollo_session::session::session_return`]).
//!
//! The service ends the host at such a move and starts the next one in the new session. The host
//! that ends decides at its goodbye whether a device may come back, and leaves the next one a note.
//! That one refuses the device's launch, or ends its stream and its game, once somebody else is
//! signed in there.
use crate::state::{AppStop, Host, Launch, Session, Shared, app_identity};
use butterpollo_session::session::{
    Role,
    session_return::{Note, Owner, Returned, Switch, comes_back},
};
use butterpollo_win_io::process::{console_session, own_session_owner, session_owner};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Why a returning device's launch is refused; its next one is one somebody pressed.
pub const OTHER_ACCOUNT: &str =
    "Somebody else is signed in to Windows now. Start the game again if you want to stream there.";

/// Whose session this host runs in, and the note from one host to the next.
pub struct Returns {
    note: Note,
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
    if let Err(error) = h.session_return.note.leave(&s.launch.client.uuid, before) {
        tracing::warn!(error = %format!("{error:#}"), "no note for the next host; the device stays away");
        return Switch::StaysAway;
    }
    Switch::ComesBack
}

/// Holds the launch of a device that comes back by itself to the account it streamed before.
pub fn bind(h: &Host, launch: &mut Launch) -> Result<(), &'static str> {
    if launch.role == Role::Stream
        && let Some(returned) = h.session_return.note.returned(&launch.client.uuid)
    {
        launch.set_returned(returned);
    }
    allowed(h, launch)
}

/// Whether the launch may still show who is signed in now.
pub fn allowed(h: &Host, launch: &Launch) -> Result<(), &'static str> {
    if launch.returned().is_none() {
        return Ok(());
    }
    allowed_for(h, launch, &own_session_owner())
}

fn allowed_for(h: &Host, launch: &Launch, owner: &Owner) -> Result<(), &'static str> {
    if !launch.returned().is_some_and(|r| r.ends_for(owner)) {
        return Ok(());
    }
    tracing::info!(client = %launch.client.name, "somebody else is signed in; the device does not come back by itself");
    h.session_return.note.clear(&launch.client.uuid);
    Err(OTHER_ACCOUNT)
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
        || h.current_app
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|app| app.returned.is_some())
}

/// Looks who is signed in, about once a second.
pub fn watch(h: &Shared) {
    watch_for(h, &own_session_owner());
}

fn watch_for(h: &Host, owner: &Owner) {
    h.session_return.remember(owner);
    let ends = |launch: &Launch| launch.returned().is_some_and(|r| r.ends_for(owner));
    let (ended, canceled) = {
        let mut sessions = h.sessions.lock().unwrap();
        let running = sessions.active.values().filter(|s| !s.stopping());
        let ended: Vec<_> = running
            .map(|s| &s.launch)
            .chain(sessions.pending.values())
            .filter(|launch| ends(launch))
            .map(|launch| (launch.id.clone(), launch.client.uuid.clone()))
            .collect();
        let stopped = ended
            .iter()
            .flat_map(|(id, _)| sessions.request_stop(Some(id)));
        let canceled: Vec<_> = stopped.collect();
        (ended, canceled)
    };
    drop(canceled);
    for (_, device) in &ended {
        // Its next launch is one somebody pressed.
        h.session_return.note.clear(device);
    }
    if !ended.is_empty() {
        tracing::info!(
            streams = ended.len(),
            "somebody else signed in; the streams that came back by themselves end"
        );
    }
    let game = |h: &Host| {
        let app = h.current_app.lock().unwrap();
        app.as_ref()
            .filter(|app| app.returned.as_ref().is_some_and(|r| r.ends_for(owner)))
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
        session::{SESSION_SWITCH_LAUNCH_PARAMETER, SESSION_SWITCH_TERMINATION},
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
        launch
            .options
            .insert(SESSION_SWITCH_LAUNCH_PARAMETER.into(), "1".into());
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
        running.returned = session.launch.returned();
        running.deferred = Some((app, Default::default()));
        running.look_for_sign_in_now();
        *f.host.current_app.lock().unwrap() = Some(running);
    }

    fn starts_for(f: &Fixture, owner: Owner) -> bool {
        let mut app = f.host.current_app.lock().unwrap();
        app.as_mut()
            .is_some_and(|app| app.take_ready_deferred(|| owner).is_some())
    }

    #[test]
    fn a_returned_stream_and_its_waiting_game_end_when_somebody_else_signs_in() {
        for returned in [Some(ANN), None] {
            let f = Fixture::new();
            let session = stream(&f, Some(returned));
            waiting_game(&f, &session);
            let device = &session.launch.client.uuid;
            f.host.session_return.note.leave(device, returned).unwrap();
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
            assert_eq!(f.host.session_return.note.returned(device), None);
        }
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
            Err(OTHER_ACCOUNT)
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
