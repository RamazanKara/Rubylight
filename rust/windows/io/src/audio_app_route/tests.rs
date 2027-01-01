//! Per-app audio routing and journal recovery tests.
use super::*;
use std::cell::RefCell;

mod regressions;
mod watch;

const SINK: &str = r"\\?\SWD#MMDEVAPI#{steam}#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const HEADSET: &str = r"\\?\SWD#MMDEVAPI#{headset}#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const GAME: &str = r"e:\games\lego batman\legobatmanlotdk-win64-shipping.exe";

/// Windows as the routing sees it: each program's own device per role, and
/// the processes running now.
#[derive(Default)]
struct Fake {
    devices: RefCell<BTreeMap<(String, i32), String>>,
    running: RefCell<Vec<(u32, String)>>,
    /// A device Windows refuses (unplugged).
    gone: RefCell<Option<String>>,
    /// Windows answers S_OK and keeps nothing.
    ignores: std::cell::Cell<bool>,
    /// For each process listing, whether [`LISTED`] was free (checked only when
    /// `watch_listed` is set, so other tests running in parallel never touch the lock).
    listed: RefCell<Vec<bool>>,
    watch_listed: std::cell::Cell<bool>,
    other_user: std::cell::Cell<Option<u32>>,
    missing: std::cell::Cell<bool>,
    registered: std::cell::Cell<Option<bool>>,
    /// Processes that haven't opened their sound: Windows refuses both calls.
    silent: RefCell<std::collections::BTreeSet<u32>>,
}
/// The routes' lock a restore is checked against.
static LISTED: Mutex<State> = Mutex::new(State {
    active: BTreeMap::new(),
    closing: BTreeMap::new(),
    watching: false,
    voice_restore: None,
});
impl Fake {
    fn exe(&self, pid: u32) -> Result<String> {
        self.running
            .borrow()
            .iter()
            .find(|(p, _)| *p == pid)
            .map(|(_, exe)| exe.clone())
            .context("no such process")
    }
    fn device(&self, exe: &str, role: ERole) -> String {
        self.devices
            .borrow()
            .get(&(exe.into(), role.0))
            .cloned()
            .unwrap_or_default()
    }
}
impl Apps for Fake {
    fn owner(&self) -> Option<String> {
        Some("owner".into())
    }
    fn executable_missing(&self, _: &str) -> bool {
        self.missing.get()
    }
    fn package_registered(&self, owner: &str, family: &str) -> Result<bool> {
        assert_eq!((owner, family), ("owner", "example.chat_abc123"));
        self.registered
            .get()
            .context("package registry unavailable")
    }
    fn voice_process(
        &self,
        pid: u32,
        _: &str,
        owner: &str,
    ) -> Option<crate::process::AudioProcess> {
        if Some(pid) == self.other_user.get() || owner != "owner" {
            return None;
        }
        let pid = std::process::id();
        crate::process::AudioProcess::open(butterpollo_session::audio_scope::Identity {
            pid,
            started: crate::process::creation_time(pid),
        })
        .ok()
    }

    fn get(&self, pid: u32, role: ERole) -> Result<String> {
        let exe = self.exe(pid)?;
        if self.silent.borrow().contains(&pid) {
            return Err(NoSoundYet.into());
        }
        Ok(self.device(&exe, role))
    }
    fn set(&self, pid: u32, role: ERole, device: &str) -> Result<()> {
        let exe = self.exe(pid)?;
        if self.silent.borrow().contains(&pid) {
            return Err(NoSoundYet.into());
        }
        anyhow::ensure!(
            self.gone.borrow().as_deref() != Some(device),
            "element not found"
        );
        if self.ignores.get() {
            return Ok(());
        }
        self.devices
            .borrow_mut()
            .insert((exe, role.0), device.into());
        Ok(())
    }
    fn running(&self, exes: &[&str]) -> Result<Vec<(u32, String)>> {
        // Only the test that watches the lock takes it: other tests run in parallel.
        let free = !self.watch_listed.get() || LISTED.try_lock().is_ok();
        self.listed.borrow_mut().push(free);
        Ok(self
            .running
            .borrow()
            .iter()
            .filter(|(_, exe)| exes.iter().any(|e| same_program(e, exe)))
            .cloned()
            .collect())
    }
}

fn started(fake: &Fake, pid: u32) {
    fake.running.borrow_mut().push((pid, GAME.into()));
}
fn exited(fake: &Fake) {
    fake.running.borrow_mut().clear();
}

/// Routes [`GAME`] to [`SINK`] for a stream; that stream's route.
fn play(fake: &Fake, state: &mut State, directory: &tempfile::TempDir, pid: u32) -> Result<u64> {
    match route_with(fake, state, directory.path(), pid, GAME, SINK)? {
        Routed::Sink(id) => Ok(id),
        _ => anyhow::bail!("expected Routed::Sink"),
    }
}
/// Ends that stream's route; whether the game waits to be put back.
fn stop(fake: &Fake, state: &mut State, directory: &tempfile::TempDir, id: u64) -> Result<bool> {
    release_with(fake, state, directory.path(), GAME, id)
}

#[test]
fn the_game_plays_on_the_sink_and_goes_back_to_the_default_when_the_stream_ends() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    let id = play(&fake, &mut state, &directory, 7)?;
    for role in ROLES {
        assert_eq!(fake.device(GAME, role), SINK);
    }
    assert!(!stop(&fake, &mut state, &directory, id)?);
    for role in ROLES {
        assert_eq!(
            fake.device(GAME, role),
            "",
            "the game follows the default again"
        );
    }
    assert_eq!(load(directory.path())?, Journal::default());
    Ok(())
}

/// A session's end stops its game after every stream that plays it: the
/// game is put back while it runs, not left on the sink until it next
/// starts, and the streams letting go later change nothing.
#[test]
fn a_game_the_host_stops_is_put_back_before_it_stops() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    // The session's route and its stream's.
    let first = play(&fake, &mut state, &directory, 7)?;
    let second = play(&fake, &mut state, &directory, 7)?;
    assert!(!put_back_with(
        &fake,
        &mut state,
        directory.path(),
        &[GAME.into()]
    )?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(load(directory.path())?, Journal::default());
    exited(&fake);
    started(&fake, 9);
    fake.set(9, eMultimedia, HEADSET)?;
    for id in [first, second] {
        assert!(!stop(&fake, &mut state, &directory, id)?);
    }
    assert_eq!(fake.device(GAME, eMultimedia), HEADSET);
    Ok(())
}

/// A journal that can't be read is moved aside, its games kept for a
/// reset by hand, and never stops the next stream's route.
#[test]
fn an_unreadable_record_is_moved_aside() -> Result<()> {
    let directory = tempfile::tempdir()?;
    std::fs::write(
        path(directory.path()),
        b"{\"apps\": [{\"exe\": \"e:\\\\game.exe\"",
    )?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    route_with(&fake, &mut state, directory.path(), 7, GAME, SINK)?;
    assert_eq!(fake.device(GAME, eConsole), SINK);
    assert!(
        std::fs::read_to_string(directory.path().join("audio-app-recovery.unreadable.json"))?
            .contains("game.exe")
    );
    assert_eq!(load(directory.path())?.apps.len(), 1);
    Ok(())
}

/// A restore lists the processes, its slow part, without the routes' lock:
/// a stream's route never waits behind it, and a program a stream routed
/// meanwhile stays that stream's.
#[test]
fn a_restore_lists_the_processes_without_the_lock() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let fake = Fake::default();
    fake.watch_listed.set(true);
    started(&fake, 7);
    let id = play(&fake, &mut LISTED.lock().unwrap(), &directory, 7)?;
    assert!(release(&mut LISTED.lock().unwrap(), GAME, id));
    let (state, restored) = restore_unlocked(&fake, &LISTED, directory.path());
    assert!(!restored?);
    assert_eq!(*fake.listed.borrow(), [true]);
    assert_eq!(fake.device(GAME, eConsole), "");
    drop(state);
    let running = fake.running(&[GAME])?;
    // Routed again between the listing and the restore: left alone.
    route_with(
        &fake,
        &mut LISTED.lock().unwrap(),
        directory.path(),
        7,
        GAME,
        SINK,
    )?;
    let state = LISTED.lock().unwrap();
    assert!(!restore_running(
        &fake,
        &state,
        directory.path(),
        &running,
        &[]
    )?);
    assert_eq!(fake.device(GAME, eConsole), SINK);
    Ok(())
}

/// Between the put-back and the game's stop no stream routes it again (a
/// child it starts as it quits); once stopped, it is routed as before.
#[test]
fn a_game_the_host_stops_is_not_routed_again_until_it_stopped() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    let closing = Closing::mark(&mut state, vec![GAME.into()]);
    assert_eq!(
        route_with(&fake, &mut state, directory.path(), 7, GAME, SINK)?,
        Routed::Closing
    );
    assert_eq!(fake.device(GAME, eConsole), "");
    assert_eq!(load(directory.path())?, Journal::default());
    closing.unmark(&mut state);
    std::mem::forget(closing);
    assert!(matches!(
        route_with(&fake, &mut state, directory.path(), 7, GAME, SINK)?,
        Routed::Sink(_)
    ));
    Ok(())
}

/// A second unreadable record never replaces the first one's list.
#[test]
fn unreadable_records_are_all_kept() -> Result<()> {
    let directory = tempfile::tempdir()?;
    for _ in 0..2 {
        std::fs::write(path(directory.path()), b"{")?;
        load(directory.path())?;
    }
    assert!(
        directory
            .path()
            .join("audio-app-recovery.unreadable.json")
            .exists()
    );
    assert!(
        directory
            .path()
            .join("audio-app-recovery.unreadable-2.json")
            .exists()
    );
    Ok(())
}

#[test]
fn a_game_that_exited_is_put_back_when_it_next_runs() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    let id = play(&fake, &mut state, &directory, 7)?;
    exited(&fake);
    assert!(
        stop(&fake, &mut state, &directory, id)?,
        "Windows keeps the sink for the program: the restore waits for it"
    );
    assert!(restore_with(&fake, &state, directory.path())?);
    started(&fake, 9);
    assert!(!restore_with(&fake, &state, directory.path())?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(load(directory.path())?, Journal::default());
    Ok(())
}

#[test]
fn after_a_crash_the_journal_alone_puts_the_game_back() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let fake = Fake::default();
    started(&fake, 7);
    fake.set(7, eMultimedia, HEADSET)?;
    route_with(
        &fake,
        &mut State::default(),
        directory.path(),
        7,
        GAME,
        SINK,
    )?;
    // The host died: a new one starts with no streams.
    assert!(!restore_with(&fake, &State::default(), directory.path())?);
    assert_eq!(fake.device(GAME, eMultimedia), HEADSET);
    assert_eq!(fake.device(GAME, eConsole), "");
    Ok(())
}

#[test]
fn a_new_stream_before_the_restore_keeps_the_users_device() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    let first = play(&fake, &mut state, &directory, 7)?;
    exited(&fake);
    assert!(stop(&fake, &mut state, &directory, first)?);
    // Started for the next stream: it reads the sink as the game's device.
    started(&fake, 9);
    let second = play(&fake, &mut state, &directory, 9)?;
    assert_eq!(fake.device(GAME, eConsole), SINK);
    assert!(!stop(&fake, &mut state, &directory, second)?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    Ok(())
}

#[test]
fn a_device_the_user_chose_during_the_stream_stays() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    let id = play(&fake, &mut state, &directory, 7)?;
    fake.set(7, eConsole, HEADSET)?;
    assert!(!stop(&fake, &mut state, &directory, id)?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    Ok(())
}

#[test]
fn the_last_of_two_streams_of_one_game_puts_it_back() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    started(&fake, 8);
    let first = play(&fake, &mut state, &directory, 7)?;
    let second = play(&fake, &mut state, &directory, 8)?;
    assert!(!stop(&fake, &mut state, &directory, first)?);
    assert_eq!(
        fake.device(GAME, eConsole),
        SINK,
        "the other stream still plays it"
    );
    assert!(
        !restore_with(&fake, &state, directory.path())?,
        "the watcher leaves a playing game alone"
    );
    assert_eq!(fake.device(GAME, eConsole), SINK);
    assert!(!stop(&fake, &mut state, &directory, second)?);
    assert_eq!(fake.device(GAME, eConsole), "");
    Ok(())
}

#[test]
fn a_game_found_on_the_sink_without_a_record_goes_back_to_the_default() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    // The record was lost while the game was routed.
    fake.set(7, eConsole, &SINK.to_lowercase())?;
    let id = play(&fake, &mut state, &directory, 7)?;
    assert!(!stop(&fake, &mut state, &directory, id)?);
    assert_eq!(fake.device(GAME, eConsole), "");
    Ok(())
}

#[test]
fn a_device_that_is_gone_does_not_block_the_restore() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    let id = play(&fake, &mut state, &directory, 7)?;
    *fake.gone.borrow_mut() = Some(HEADSET.into());
    assert!(!stop(&fake, &mut state, &directory, id)?);
    assert_eq!(fake.device(GAME, eConsole), "", "it follows the default");
    assert_eq!(load(directory.path())?, Journal::default());
    Ok(())
}

#[test]
fn a_device_the_user_chose_is_kept_when_the_game_starts_again() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    let id = play(&fake, &mut state, &directory, 7)?;
    fake.set(7, eConsole, HEADSET)?;
    exited(&fake);
    assert!(stop(&fake, &mut state, &directory, id)?);
    started(&fake, 9);
    assert_eq!(
        route_with(&fake, &mut state, directory.path(), 9, GAME, SINK)?,
        Routed::Users(HEADSET.into())
    );
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    // The pending entry still puts the other role back.
    assert!(!restore_with(&fake, &state, directory.path())?);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    Ok(())
}

#[test]
fn a_route_windows_does_not_keep_fails_loudly_and_leaves_nothing() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.ignores.set(true);
    let error = route_with(&fake, &mut state, directory.path(), 7, GAME, SINK).unwrap_err();
    assert!(
        format!("{error:#}").contains("not the virtual sink"),
        "{error:#}"
    );
    assert!(state.active.is_empty());
    assert_eq!(load(directory.path())?, Journal::default());
    Ok(())
}

#[test]
fn a_store_game_is_the_same_program_after_an_update() {
    let old = r"c:\program files\windowsapps\studio.game_1.0.2.0_x64__abc123\game\game.exe";
    let new = r"c:\program files\windowsapps\studio.game_1.0.3.0_x64__abc123\game\game.exe";
    let other = r"c:\program files\windowsapps\studio.other_1.0.3.0_x64__abc123\game\game.exe";
    assert!(same_program(old, new));
    assert!(!same_program(old, other));
    assert!(!same_program(
        GAME,
        r"d:\games\lego batman\legobatmanlotdk-win64-shipping.exe"
    ));
}

#[test]
fn changing_virtual_sink_does_not_mistake_previous_sink_for_a_user_device() -> Result<()> {
    const SINK_2: &str = r"\\?\SWD#MMDEVAPI#{vbcable}#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    // Routed to SINK_1, then game exits while restore waits.
    let first = play(&fake, &mut state, &directory, 7)?;
    exited(&fake);
    assert!(stop(&fake, &mut state, &directory, first)?);
    // User switches virtual_sink setting from SINK to SINK_2 before next stream.
    started(&fake, 9);
    let Routed::Sink(second) = route_with(&fake, &mut state, directory.path(), 9, GAME, SINK_2)?
    else {
        anyhow::bail!("expected Routed::Sink");
    };
    for role in ROLES {
        assert_eq!(fake.device(GAME, role), SINK_2);
    }
    // Teardown restores the original HEADSET, not SINK_1.
    assert!(!stop(&fake, &mut state, &directory, second)?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    Ok(())
}

#[test]
fn volume_mixer_reset_to_default_updates_before_and_routes_to_virtual_sink() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    let first = play(&fake, &mut state, &directory, 7)?;
    exited(&fake);
    assert!(stop(&fake, &mut state, &directory, first)?);
    // User resets game to Windows Default ("") in Volume Mixer before next stream.
    started(&fake, 9);
    fake.set(9, eConsole, "")?;
    fake.set(9, eMultimedia, "")?;
    let second = play(&fake, &mut state, &directory, 9)?;
    assert_eq!(fake.device(GAME, eConsole), SINK);
    assert_eq!(fake.device(GAME, eMultimedia), SINK);
    // Teardown restores Default ("") rather than the old HEADSET.
    assert!(!stop(&fake, &mut state, &directory, second)?);
    assert_eq!(fake.device(GAME, eConsole), "");
    assert_eq!(fake.device(GAME, eMultimedia), "");
    Ok(())
}

#[test]
fn app_route_users_device_distinguishes_sink_closing_and_users() {
    let make = |routed| AppRoute {
        directory: PathBuf::new(),
        exe: GAME.into(),
        pid: 1,
        sink_id: "{steam}".into(),
        sink: "Steam".into(),
        routed,
    };
    let sink = make(Routed::Sink(1));
    let closing = make(Routed::Closing);
    let users = make(Routed::Users(HEADSET.into()));
    assert_eq!(sink.users_device(), None);
    assert_eq!(closing.users_device(), None);
    assert_eq!(users.users_device(), Some(HEADSET));
    std::mem::forget((sink, closing, users));
}

#[test]
fn stale_route_dropped_after_put_back_and_new_stream_never_restores_games_speakers() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 7);
    fake.set(7, eConsole, HEADSET)?;
    let Routed::Sink(old_id) = route_with(&fake, &mut state, directory.path(), 7, GAME, SINK)?
    else {
        panic!("expected Routed::Sink");
    };
    assert_eq!(fake.device(GAME, eConsole), SINK);
    // Stream 1 ends / game restarts: put_back forgets old active tokens, then Stream 2 routes it.
    forget(&mut state, &[GAME.into()]);
    started(&fake, 9);
    let Routed::Sink(new_id) = route_with(&fake, &mut state, directory.path(), 9, GAME, SINK)?
    else {
        panic!("expected Routed::Sink");
    };
    assert_ne!(old_id, new_id);
    // Old AppRoute dropping after Stream 2 started must NOT decrement Stream 2 or restore speakers.
    assert!(!stop(&fake, &mut state, &directory, old_id)?);
    assert_eq!(fake.device(GAME, eConsole), SINK);
    // Stream 2's own drop restores when the game next starts (or immediately if still running).
    exited(&fake);
    assert!(stop(&fake, &mut state, &directory, new_id)?);
    assert_eq!(fake.device(GAME, eConsole), SINK);
    started(&fake, 11);
    assert!(!restore_with(&fake, &state, directory.path())?);
    assert_eq!(fake.device(GAME, eConsole), HEADSET);
    Ok(())
}

#[test]
fn route_unlocked_releases_state_lock_before_listing_processes_on_error() -> Result<()> {
    struct LockCheck<'a> {
        fake: &'a Fake,
        state: &'a Mutex<State>,
        lock_free_in_running: RefCell<Vec<bool>>,
    }
    impl Apps for LockCheck<'_> {
        fn get(&self, pid: u32, role: ERole) -> Result<String> {
            self.fake.get(pid, role)
        }
        fn set(&self, pid: u32, role: ERole, device: &str) -> Result<()> {
            self.fake.set(pid, role, device)
        }
        fn running(&self, exes: &[&str]) -> Result<Vec<(u32, String)>> {
            self.lock_free_in_running
                .borrow_mut()
                .push(self.state.try_lock().is_ok());
            self.fake.running(exes)
        }
    }
    let directory = tempfile::tempdir()?;
    let fake = Fake::default();
    fake.ignores.set(true);
    started(&fake, 7);
    let state = Mutex::new(State::default());
    let apps = LockCheck {
        fake: &fake,
        state: &state,
        lock_free_in_running: RefCell::new(Vec::new()),
    };
    let error = route_unlocked(&apps, &state, directory.path(), 7, GAME, SINK).unwrap_err();
    assert!(
        format!("{error:#}").contains("not the virtual sink"),
        "{error:#}"
    );
    assert_eq!(*apps.lock_free_in_running.borrow(), [true]);
    assert!(state.lock().unwrap().active.is_empty());
    assert_eq!(load(directory.path())?, Journal::default());
    Ok(())
}

fn chat(fake: &Fake, state: &mut State, dir: &tempfile::TempDir, pid: u32) -> Result<u64> {
    voice::pin(
        fake,
        state,
        dir.path(),
        voice::Target {
            pid,
            exe: &fake.exe(pid)?,
            owner: "owner",
            capture: SINK,
            output: HEADSET,
        },
    )
}

#[test]
fn voice_chat_routes_the_apps_communications_and_keeps_a_users_later_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    let mut state = State::default();
    started(&fake, 10);
    const OTHER: &str = r"\\?\SWD#MMDEVAPI#{other}#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
    fake.set(10, eConsole, OTHER)?;
    let id = chat(&fake, &mut state, &dir, 10)?;
    assert_eq!(fake.device(GAME, eConsole), OTHER);
    assert_eq!(fake.device(GAME, eMultimedia), HEADSET);
    assert_eq!(fake.device(GAME, eCommunications), HEADSET);
    fake.set(10, eMultimedia, "chosen")?;
    fake.set(10, eCommunications, "")?;
    assert!(!stop(&fake, &mut state, &dir, id)?);
    assert_eq!(fake.device(GAME, eConsole), OTHER);
    assert_eq!(fake.device(GAME, eMultimedia), "chosen");
    assert_eq!(fake.device(GAME, eCommunications), "");
    Ok(())
}

#[test]
fn voice_chat_closed_at_disconnect_recovers_on_a_child_audio_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 10);
    let id = chat(&fake, &mut state, &dir, 10)?;
    // Older versions also moved explicit pins. Recovery must still put
    // them back, although a new stream leaves them untouched.
    let mut journal = load(dir.path())?;
    journal.apps[0].voice.as_mut().unwrap().communications = SINK.into();
    save(dir.path(), &journal)?;
    exited(&fake);
    assert!(stop(&fake, &mut state, &dir, id)?);
    state.voice_restore = Some(std::thread::current());
    let state = Mutex::new(state);
    started(&fake, 11);
    fake.silent.borrow_mut().insert(11);
    assert!(voice::restore_pending(&fake, &state, dir.path()));
    assert!(state.lock().unwrap().voice_restore.is_some());
    started(&fake, 12);
    assert!(!voice::restore_pending(&fake, &state, dir.path()));
    assert!(state.lock().unwrap().voice_restore.is_none());
    assert_eq!(fake.device(GAME, eCommunications), SINK);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(load(dir.path())?, Journal::default());
    Ok(())
}

#[test]
fn voice_chat_pending_restore_survives_host_restart_in_either_start_order() -> Result<()> {
    for app_first in [true, false] {
        let dir = tempfile::tempdir()?;
        let (fake, mut state) = (Fake::default(), State::default());
        started(&fake, 10);
        let id = chat(&fake, &mut state, &dir, 10)?;
        let mut journal = load(dir.path())?;
        journal.apps[0].before[1] = SINK.into();
        save(dir.path(), &journal)?;
        exited(&fake);
        assert!(stop(&fake, &mut state, &dir, id)?);
        let restarted = Mutex::new(State::default());
        if !app_first {
            assert!(voice::restore_pending(&fake, &restarted, dir.path()));
        }
        started(&fake, 15);
        fake.set(15, eCommunications, "new selection")?;
        assert!(!voice::restore_pending(&fake, &restarted, dir.path()));
        assert_eq!(fake.device(GAME, eMultimedia), SINK);
        assert_eq!(fake.device(GAME, eCommunications), "new selection");
        assert!(load(dir.path())?.apps.is_empty());
    }
    Ok(())
}

#[test]
fn voice_chat_recovery_waits_for_the_same_account_after_a_crash_and_app_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    started(&fake, 10);
    chat(&fake, &mut State::default(), &dir, 10)?;
    let mut journal = load(dir.path())?;
    journal.apps[0].voice.as_mut().unwrap().communications = SINK.into();
    save(dir.path(), &journal)?;
    exited(&fake);
    let after_crash = State::default();
    assert!(restore_with(&fake, &after_crash, dir.path())?);
    fake.other_user.set(Some(11));
    started(&fake, 11); // another account runs the same executable
    assert!(restore_with(&fake, &after_crash, dir.path())?);
    assert_eq!(fake.device(GAME, eCommunications), HEADSET);
    started(&fake, 12);
    assert!(!restore_with(&fake, &after_crash, dir.path())?);
    assert_eq!(fake.device(GAME, eCommunications), SINK);
    assert_eq!(fake.device(GAME, eConsole), "");
    Ok(())
}

#[test]
fn voice_chat_app_can_start_late_and_restart_without_overwriting_a_manual_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 10);
    fake.silent.borrow_mut().insert(10);
    assert!(chat(&fake, &mut state, &dir, 10).is_err());
    assert_eq!(load(dir.path())?, Journal::default());
    fake.silent.borrow_mut().clear();
    let first = chat(&fake, &mut state, &dir, 10)?;
    exited(&fake);
    started(&fake, 12);
    assert_eq!(fake.device(GAME, eCommunications), HEADSET);
    fake.set(12, eCommunications, "chosen")?;
    let second = chat(&fake, &mut state, &dir, 12)?;
    stop(&fake, &mut state, &dir, first)?;
    assert_eq!(fake.device(GAME, eMultimedia), HEADSET);
    assert_eq!(fake.device(GAME, eCommunications), "chosen");
    assert!(!stop(&fake, &mut state, &dir, second)?);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(fake.device(GAME, eCommunications), "chosen");
    Ok(())
}

#[test]
fn voice_chat_cannot_take_a_game_route_or_force_an_unavailable_device() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 10);
    let game = play(&fake, &mut state, &dir, 10)?;
    assert!(chat(&fake, &mut state, &dir, 10).is_err());
    assert_eq!(fake.device(GAME, eMultimedia), SINK);
    assert_eq!(fake.device(GAME, eCommunications), "");
    assert!(!stop(&fake, &mut state, &dir, game)?);
    fake.ignores.set(true);
    assert!(chat(&fake, &mut state, &dir, 10).is_err());
    assert!(!restore_with(&fake, &state, dir.path())?);
    assert_eq!(fake.device(GAME, eMultimedia), "");
    assert_eq!(load(dir.path())?, Journal::default());
    Ok(())
}

#[test]
fn voice_chat_restores_two_programs_independently() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    let other = r"c:\voice\chat.exe";
    started(&fake, 10);
    fake.running.borrow_mut().push((12, other.into()));
    let first = chat(&fake, &mut state, &dir, 10)?;
    let second = chat(&fake, &mut state, &dir, 12)?;
    stop(&fake, &mut state, &dir, first)?;
    assert_eq!(fake.device(GAME, eCommunications), "");
    assert_eq!(fake.device(other, eCommunications), HEADSET);
    assert!(!release_with(&fake, &mut state, dir.path(), other, second)?);
    assert_eq!(fake.device(other, eCommunications), "");
    assert_eq!(load(dir.path())?, Journal::default());
    Ok(())
}
