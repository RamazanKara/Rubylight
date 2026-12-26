use super::*;
use std::collections::HashMap;

/// The global profile as a map: a missing key reads as the driver default.
#[derive(Default)]
struct Fake {
    stored: HashMap<u32, u32>,
    driver: Option<u32>,
    saves: usize,
    /// Another program has the settings open. The driver refuses only the save, and the next
    /// session then reads the old values: here nothing changes to begin with.
    locked: bool,
    /// The driver refuses this one key.
    refuses: Option<u32>,
}

impl Store for Fake {
    fn get(&mut self, id: u32) -> Result<Option<u32>> {
        Ok(self.stored.get(&id).copied())
    }
    fn set(&mut self, id: u32, value: u32) -> Result<()> {
        anyhow::ensure!(!self.locked, "the driver settings are locked");
        anyhow::ensure!(self.refuses != Some(id), "the driver refuses the key");
        self.stored.insert(id, value);
        Ok(())
    }
    fn delete(&mut self, id: u32) -> Result<()> {
        anyhow::ensure!(!self.locked, "the driver settings are locked");
        self.stored.remove(&id);
        Ok(())
    }
    fn save(&mut self) -> Result<()> {
        self.saves += 1;
        Ok(())
    }
    fn driver(&mut self) -> Option<u32> {
        self.driver
    }
}

/// The controller's way to a [`Fake`] the test also sees.
struct Backend(std::sync::Arc<std::sync::Mutex<Fake>>);
impl RadeonBackend for Backend {
    fn read(&mut self, _: i32) -> Result<Vec<Setting>, BackendError> {
        read(&mut *self.0.lock().unwrap()).map_err(|e| BackendError(e.to_string()))
    }
    fn write(&mut self, _: i32, id: &str, value: &Value) -> Result<(), BackendError> {
        write(&mut *self.0.lock().unwrap(), id, value)
    }
    fn snapshot_keys(
        &mut self,
        _: i32,
        id: &str,
    ) -> Result<Option<Vec<(u32, Option<u32>)>>, BackendError> {
        snapshot_keys(&mut *self.0.lock().unwrap(), id)
    }
    fn restore_raw(&mut self, entry: &Entry) -> Result<bool, BackendError> {
        restore_raw_keys(&mut *self.0.lock().unwrap(), entry)
    }
    fn gpus(&mut self) -> Result<Vec<GpuInfo>, BackendError> {
        Ok(vec![GpuInfo {
            id: 0,
            name: "NVIDIA GeForce RTX 5070".into(),
            driver: "581.02".into(),
        }])
    }
}

fn find<'a>(settings: &'a [Setting], id: &str) -> &'a Setting {
    settings
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

fn value_of(store: &mut Fake, id: &str) -> Value {
    find(&read(store).unwrap(), id).value.clone().unwrap()
}

#[test]
fn an_untouched_driver_reads_as_the_control_panels_defaults() {
    let mut store = Fake {
        driver: Some(58102),
        ..Fake::default()
    };
    let settings = read(&mut store).unwrap();
    let expected = [
        ("nvidia_low_latency.mode", Value::Choice("off".into())),
        ("nvidia_frame_rate_limit.fps", Value::Int(0)),
        ("nvidia_vsync.mode", Value::Choice("application".into())),
        ("nvidia_power.mode", Value::Choice("optimal_power".into())),
        (
            "nvidia_texture_filtering.quality",
            Value::Choice("quality".into()),
        ),
        (
            "nvidia_anisotropic_filtering.mode",
            Value::Choice("application".into()),
        ),
        ("nvidia_smooth_motion.enabled", Value::Bool(false)),
    ];
    assert_eq!(settings.len(), expected.len());
    for (id, value) in expected {
        let setting = find(&settings, id);
        assert_eq!(setting.value.as_ref(), Some(&value), "{id}");
        assert_eq!(setting.state, State::Configurable, "{id}");
        if setting.kind == Kind::Choice {
            let Value::Choice(name) = &value else {
                unreachable!()
            };
            assert!(setting.options.iter().any(|o| &o.value == name), "{id}");
        }
    }
    // The groups are NVIDIA's own, so no Radeon id or saved Radeon value ever reaches them.
    assert!(
        settings
            .iter()
            .all(|s| s.group.starts_with("nvidia_") && s.id.starts_with(s.group))
    );
}

#[test]
fn every_offered_value_writes_and_reads_back() {
    let mut store = Fake::default();
    for setting in read(&mut store).unwrap() {
        let values: Vec<Value> = match setting.kind {
            Kind::Choice => setting
                .options
                .iter()
                .map(|o| Value::Choice(o.value.clone()))
                .collect(),
            Kind::Toggle => vec![Value::Bool(true), Value::Bool(false)],
            Kind::Integer => vec![Value::Int(141), Value::Int(1023), Value::Int(0)],
            Kind::Action => vec![],
        };
        for value in values {
            write(&mut store, setting.id, &value).unwrap();
            assert_eq!(value_of(&mut store, setting.id), value, "{}", setting.id);
        }
    }
}

/// The three keys of Low Latency Mode, as the NVIDIA Control Panel writes them.
#[test]
fn low_latency_ultra_sets_the_control_panels_three_keys() {
    let mut store = Fake::default();
    write(
        &mut store,
        "nvidia_low_latency.mode",
        &Value::Choice("ultra".into()),
    )
    .unwrap();
    assert_eq!(store.stored[&PRERENDERLIMIT], 1);
    assert_eq!(store.stored[&ULL_CPL_STATE], 2);
    assert_eq!(store.stored[&ULL_ENABLED], 1);
    assert_eq!(store.saves, 1);
    write(
        &mut store,
        "nvidia_low_latency.mode",
        &Value::Choice("off".into()),
    )
    .unwrap();
    assert_eq!(
        [PRERENDERLIMIT, ULL_CPL_STATE, ULL_ENABLED].map(|k| store.stored[&k]),
        [0, 0, 0]
    );
}

/// What the panel can't write back exactly stays untouched: a pre-rendered limit of 3, a
/// half-rate V-Sync, an anisotropic override with an odd level.
#[test]
fn values_outside_the_options_are_read_only_custom() {
    let mut store = Fake::default();
    store.stored.insert(PRERENDERLIMIT, 3);
    store.stored.insert(VSYNCMODE, 0x3261_0244);
    store.stored.insert(ANISO_MODE_SELECTOR, 1);
    store.stored.insert(ANISO_MODE_LEVEL, 3);
    store.stored.insert(PREFERRED_PSTATE, 4);
    let settings = read(&mut store).unwrap();
    for id in [
        "nvidia_low_latency.mode",
        "nvidia_vsync.mode",
        "nvidia_anisotropic_filtering.mode",
        "nvidia_power.mode",
    ] {
        let setting = find(&settings, id);
        assert_eq!(setting.value, Some(Value::Choice("custom".into())), "{id}");
        assert_eq!(setting.state, State::ReadOnly, "{id}");
        assert!(!setting.options.iter().any(|o| o.value == "custom"), "{id}");
        assert!(
            setting.notes.iter().any(|n| n.contains("leaves it")),
            "{id}"
        );
    }
}

#[test]
fn smooth_motion_needs_driver_571_86_and_keeps_a_chosen_api_mask() {
    let mut store = Fake {
        driver: Some(56694),
        ..Fake::default()
    };
    let smooth = find(&read(&mut store).unwrap(), "nvidia_smooth_motion.enabled").clone();
    assert_eq!(smooth.state, State::NeedsExternalSetup);
    assert!(
        smooth.notes.iter().any(|n| n.contains("566.94")),
        "{:?}",
        smooth.notes
    );

    let mut store = Fake {
        driver: Some(57186),
        ..Fake::default()
    };
    assert_eq!(
        find(&read(&mut store).unwrap(), "nvidia_smooth_motion.enabled").state,
        State::Configurable
    );
    write(
        &mut store,
        "nvidia_smooth_motion.enabled",
        &Value::Bool(true),
    )
    .unwrap();
    assert_eq!(store.stored[&SMOOTH_MOTION_APIS], SMOOTH_MOTION_ALL_APIS);
    store.stored.insert(SMOOTH_MOTION_APIS, 2);
    write(
        &mut store,
        "nvidia_smooth_motion.enabled",
        &Value::Bool(false),
    )
    .unwrap();
    write(
        &mut store,
        "nvidia_smooth_motion.enabled",
        &Value::Bool(true),
    )
    .unwrap();
    assert_eq!(
        store.stored[&SMOOTH_MOTION_APIS], 2,
        "a mask set elsewhere stays"
    );
}

#[test]
fn values_the_setting_does_not_take_are_refused_before_anything_is_written() {
    let mut store = Fake::default();
    for (id, value) in [
        ("nvidia_vsync.mode", Value::Choice("custom".into())),
        ("nvidia_frame_rate_limit.fps", Value::Int(1024)),
        ("nvidia_frame_rate_limit.fps", Value::Bool(true)),
        (
            "nvidia_anisotropic_filtering.mode",
            Value::Choice("3x".into()),
        ),
        ("anti_lag.level", Value::Choice("on".into())),
    ] {
        assert!(write(&mut store, id, &value).is_err(), "{id} {value:?}");
    }
    assert!(store.stored.is_empty());
    assert_eq!(store.saves, 0);
}

/// The Radeon controller journals and restores NVIDIA settings unchanged: a stream's write is
/// put back at its end.
#[test]
fn the_controller_journals_and_restores_nvidia_settings() {
    use crate::radeon::{Change, Controller, Scope};
    let dir = tempfile::tempdir().unwrap();
    let mut store = Fake::default();
    store.stored.insert(FRL_FPS, 90);
    let store = std::sync::Arc::new(std::sync::Mutex::new(store));
    let mut controller = Controller::new(Backend(store.clone()), dir.path().join(JOURNAL_FILE));
    let changes = vec![
        Change {
            id: "nvidia_low_latency.mode".into(),
            value: Value::Choice("ultra".into()),
        },
        Change {
            id: "nvidia_frame_rate_limit.fps".into(),
            value: Value::Int(141),
        },
    ];
    let after = controller.apply("session", 0, &changes).unwrap();
    assert_eq!(
        find(&after, "nvidia_frame_rate_limit.fps").value,
        Some(Value::Int(141))
    );
    controller.restore(Scope::Session("session")).unwrap();
    let settings = controller.backend().read(0).unwrap();
    assert_eq!(
        find(&settings, "nvidia_frame_rate_limit.fps").value,
        Some(Value::Int(90))
    );
    assert_eq!(
        find(&settings, "nvidia_low_latency.mode").value,
        Some(Value::Choice("off".into()))
    );
    // Absent DRS keys restore via deletion rather than writing explicit defaults, and
    // companion keys (e.g. SMOOTH_MOTION_APIS, ANISO_MODE_LEVEL) restore cleanly too.
    assert!(
        !store.lock().unwrap().stored.contains_key(&PRERENDERLIMIT),
        "absent low-latency keys must be deleted rather than written as defaults"
    );
}

#[test]
fn restore_deletes_absent_keys_and_preserves_companions_raw_frl_and_machine_scope() {
    use crate::radeon::{Change, Controller, Scope};
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(JOURNAL_FILE);
    let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
    {
        let mut s = store.lock().unwrap();
        s.driver = Some(58102);
        // Original frame rate cap above UI 0x3FF ceiling, plus absent Smooth Motion &
        // Anisotropic Filtering keys.
        s.stored.insert(FRL_FPS, 1200);
    }

    // Machine-scoped controller applies & restores even when nobody is signed in.
    let mut controller = Controller::new(Backend(store.clone()), journal.clone())
        .with_machine_scope(true)
        .with_user(|| None);
    let changes = vec![
        Change {
            id: "nvidia_smooth_motion.enabled".into(),
            value: Value::Bool(true),
        },
        Change {
            id: "nvidia_anisotropic_filtering.mode".into(),
            value: Value::Choice("8x".into()),
        },
        Change {
            id: "nvidia_frame_rate_limit.fps".into(),
            value: Value::Int(120),
        },
    ];
    controller.apply("s1", 0, &changes).unwrap();
    {
        let s = store.lock().unwrap();
        assert_eq!(s.stored[&SMOOTH_MOTION], 1);
        assert_eq!(s.stored[&SMOOTH_MOTION_APIS], SMOOTH_MOTION_ALL_APIS);
        assert_eq!(s.stored[&ANISO_MODE_SELECTOR], 1);
        assert_eq!(s.stored[&ANISO_MODE_LEVEL], 8);
        assert_eq!(s.stored[&FRL_FPS], 120);
    }

    // New controller instance with a different (or absent) user recovers everything cleanly.
    let mut recovery = Controller::new(Backend(store.clone()), journal)
        .with_machine_scope(true)
        .with_user(|| Some("S-1-5-21-999-888".into()));
    let report = recovery.recover_on_startup().unwrap();
    assert!(report.is_clean(), "{report:?}");
    let s = store.lock().unwrap();
    assert!(!s.stored.contains_key(&SMOOTH_MOTION));
    assert!(!s.stored.contains_key(&SMOOTH_MOTION_APIS));
    assert!(!s.stored.contains_key(&ANISO_MODE_SELECTOR));
    assert!(!s.stored.contains_key(&ANISO_MODE_LEVEL));
    assert_eq!(s.stored.get(&FRL_FPS).copied(), Some(1200));

    // Pre-existing/legacy journal entries with ANISO changed -> "application" and out-of-range
    // FRL_FPS without `raw` snapshot also restore raw values cleanly.
    drop(s);
    store.lock().unwrap().stored.insert(ANISO_MODE_LEVEL, 16);
    store.lock().unwrap().stored.insert(ANISO_MODE_SELECTOR, 1);
    let legacy_entry = Entry {
        gpu: 0,
        id: "nvidia_frame_rate_limit.fps".into(),
        session: "legacy".into(),
        original: Value::Int(1440),
        written: Value::Int(120),
        side_effect: false,
        user: "S-1-5-21-old-user".into(),
        raw: None,
        before: None,
        raw_left: Vec::new(),
    };
    store.lock().unwrap().stored.insert(FRL_FPS, 120);
    let mut legacy_journal = crate::radeon::Journal::default();
    legacy_journal.entries.push(legacy_entry);
    let legacy_path = dir.path().join("legacy-nvidia.json");
    legacy_journal.save(&legacy_path).unwrap();
    let mut legacy_ctrl = Controller::new(Backend(store.clone()), legacy_path)
        .with_machine_scope(true)
        .with_user(|| None);
    let report = legacy_ctrl.restore(Scope::All).unwrap();
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(
        store.lock().unwrap().stored.get(&FRL_FPS).copied(),
        Some(1440)
    );
}

/// Switched there and back during a stream, the profile is as it was, key for key.
#[test]
fn a_setting_switched_there_and_back_leaves_no_keys_behind() {
    use crate::radeon::{Change, Controller, Scope};
    for (id, there, back) in [
        (
            "nvidia_anisotropic_filtering.mode",
            Value::Choice("16x".into()),
            Value::Choice("application".into()),
        ),
        (
            "nvidia_smooth_motion.enabled",
            Value::Bool(true),
            Value::Bool(false),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
        let mut host = Controller::new(Backend(store.clone()), dir.path().join(JOURNAL_FILE))
            .with_machine_scope(true);
        for value in [there, back] {
            let change = Change {
                id: id.into(),
                value,
            };
            host.apply("s1", 0, &[change]).unwrap();
        }
        let report = host.restore(Scope::Session("s1")).unwrap();
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(store.lock().unwrap().stored, HashMap::new(), "{id}");
    }
}

/// An API mask the user narrows while Smooth Motion is on stays, also when the host writes again.
#[test]
fn a_key_the_user_changes_during_a_stream_stays() {
    use crate::radeon::{Change, Controller, Scope};
    for writes_again in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
        let mut host = Controller::new(Backend(store.clone()), dir.path().join(JOURNAL_FILE))
            .with_machine_scope(true);
        let on = Change {
            id: "nvidia_smooth_motion.enabled".into(),
            value: Value::Bool(true),
        };
        host.apply("s1", 0, std::slice::from_ref(&on)).unwrap();
        store.lock().unwrap().stored.insert(SMOOTH_MOTION_APIS, 2);
        if writes_again {
            host.apply("s1", 0, &[on]).unwrap();
        }
        host.restore(Scope::Session("s1")).unwrap();
        assert_eq!(
            store.lock().unwrap().stored,
            HashMap::from([(SMOOTH_MOTION_APIS, 2)]),
            "written again: {writes_again}"
        );
    }
}

/// A refused request leaves the stream's earlier change in place instead of the user's value.
#[test]
fn a_refused_change_goes_back_to_what_the_request_found() {
    use crate::radeon::{Change, Controller, Scope};
    let dir = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
    let mut host = Controller::new(Backend(store.clone()), dir.path().join(JOURNAL_FILE))
        .with_machine_scope(true);
    let limit = |fps| Change {
        id: FRAME_LIMIT.into(),
        value: Value::Int(fps),
    };
    host.apply("s1", 0, &[limit(60)]).unwrap();
    store.lock().unwrap().refuses = Some(VSYNCMODE);
    let vsync = Change {
        id: "nvidia_vsync.mode".into(),
        value: Value::Choice("on".into()),
    };
    let error = host.apply("s1", 0, &[limit(120), vsync]).unwrap_err();
    assert!(!error.message.contains("could not put back"), "{error}");
    assert_eq!(store.lock().unwrap().stored[&FRL_FPS], 60);
    host.restore(Scope::Session("s1")).unwrap();
    assert_eq!(store.lock().unwrap().stored, HashMap::new());
}

/// What a stream's frame limit leaves behind when its host dies, and what the crash watcher or
/// the next host's start makes of it.
#[test]
fn a_streams_frame_limit_goes_back_after_a_crash() {
    use super::frame_limit::put_back;
    use crate::radeon::{Change, Controller, Journal};
    let change = |id: &str, fps| Change {
        id: id.into(),
        value: Value::Int(fps),
    };
    // The user's value, what the driver holds when the watcher comes, what it holds afterwards.
    for (user, found, after) in [
        (None, Some(60), None),
        (Some(144), Some(60), Some(144)),
        // Kept as the driver had it, also above what the control panel offers.
        (Some(5000), Some(60), Some(5000)),
        // Changed on the PC since: that wins.
        (Some(144), Some(90), Some(90)),
        // The driver was installed anew meanwhile, which forgets every setting.
        (Some(144), None, None),
        // The crash came between the journal and the write.
        (Some(144), Some(144), Some(144)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join(JOURNAL_FILE);
        let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
        store
            .lock()
            .unwrap()
            .stored
            .extend(user.map(|fps| (FRL_FPS, fps)));
        let mut host =
            Controller::new(Backend(store.clone()), journal.clone()).with_machine_scope(true);
        host.apply(FRAME_LIMIT_SESSION, 0, &[change(FRAME_LIMIT, 60)])
            .unwrap();
        // A device's own choice of another setting is the worker's to put back.
        let ultra = Change {
            id: "nvidia_low_latency.mode".into(),
            value: Value::Choice("ultra".into()),
        };
        host.apply("tablet", 0, &[ultra]).unwrap();
        drop(host);
        {
            let mut store = store.lock().unwrap();
            store.stored.remove(&FRL_FPS);
            store.stored.extend(found.map(|fps| (FRL_FPS, fps)));
        }
        put_back(Backend(store.clone()), &journal).unwrap();
        let case = format!("{user:?} {found:?}");
        assert_eq!(
            store.lock().unwrap().stored.get(&FRL_FPS).copied(),
            after,
            "{case}"
        );
        let left = Journal::load(&journal).unwrap().entries;
        assert_eq!(left.len(), 1, "{case}");
        assert_eq!(left[0].session, "tablet");
        assert_eq!(store.lock().unwrap().stored[&ULL_ENABLED], 1);
        // Again, as the next host's start does: nothing is left to do.
        put_back(Backend(store.clone()), &journal).unwrap();
        assert_eq!(
            store.lock().unwrap().stored.get(&FRL_FPS).copied(),
            after,
            "{case}"
        );
    }
}

/// The host died while it changed the limit's rate: the driver still holds the earlier one.
#[test]
fn a_frame_limit_a_crash_left_between_two_rates_goes_back() {
    use super::frame_limit::put_back;
    use crate::radeon::{Change, Controller, Journal};
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(JOURNAL_FILE);
    let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
    let mut host =
        Controller::new(Backend(store.clone()), journal.clone()).with_machine_scope(true);
    let limit = Change {
        id: FRAME_LIMIT.into(),
        value: Value::Int(60),
    };
    host.apply(FRAME_LIMIT_SESSION, 0, &[limit]).unwrap();
    let mut left = Journal::load(&journal).unwrap();
    let mut next = left.entries[0].clone();
    (next.original, next.written) = (Value::Int(60), Value::Int(120));
    left.record(next);
    left.save(&journal).unwrap();
    put_back(Backend(store.clone()), &journal).unwrap();
    assert_eq!(store.lock().unwrap().stored, HashMap::new());
}

/// A profile that refuses the original keeps the journal, and the caller hears of it.
#[test]
fn a_frame_limit_that_cannot_go_back_stays_journaled() {
    use super::frame_limit::put_back;
    use crate::radeon::{Change, Controller, Journal};
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(JOURNAL_FILE);
    let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
    let mut host =
        Controller::new(Backend(store.clone()), journal.clone()).with_machine_scope(true);
    let limit = Change {
        id: FRAME_LIMIT.into(),
        value: Value::Int(60),
    };
    host.apply(FRAME_LIMIT_SESSION, 0, &[limit]).unwrap();
    store.lock().unwrap().locked = true;
    assert!(put_back(Backend(store.clone()), &journal).is_err());
    assert_eq!(Journal::load(&journal).unwrap().entries.len(), 1);
    store.lock().unwrap().locked = false;
    put_back(Backend(store.clone()), &journal).unwrap();
    assert!(Journal::load(&journal).unwrap().entries.is_empty());
    assert!(!store.lock().unwrap().stored.contains_key(&FRL_FPS));
}

/// A driver that never answers keeps nobody waiting, and the next start finds the journal.
#[test]
fn a_driver_that_hangs_keeps_only_its_own_thread() {
    use super::frame_limit::put_back;
    use crate::radeon::{Change, Controller, Journal};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(JOURNAL_FILE);
    let store = std::sync::Arc::new(std::sync::Mutex::new(Fake::default()));
    let mut host =
        Controller::new(Backend(store.clone()), journal.clone()).with_machine_scope(true);
    let limit = Change {
        id: FRAME_LIMIT.into(),
        value: Value::Int(60),
    };
    host.apply(FRAME_LIMIT_SESSION, 0, &[limit]).unwrap();
    // While this is held every call into the driver waits.
    let hangs = store.lock().unwrap();
    let (theirs, file) = (store.clone(), journal.clone());
    let (gone, over) = std::sync::mpsc::channel();
    let before = Instant::now();
    let error = within(Duration::from_millis(50), move || {
        let result = put_back(Backend(theirs), &file);
        let _ = gone.send(());
        result
    })
    .unwrap_err();
    assert!(before.elapsed() < Duration::from_secs(5));
    assert!(format!("{error:#}").contains("did not answer"), "{error:#}");
    assert_eq!(hangs.stored[&FRL_FPS], 60);
    assert_eq!(Journal::load(&journal).unwrap().entries.len(), 1);
    // The driver comes round.
    drop(hangs);
    over.recv_timeout(Duration::from_secs(30)).unwrap();
    put_back(Backend(store.clone()), &journal).unwrap();
    assert!(!store.lock().unwrap().stored.contains_key(&FRL_FPS));
    assert!(Journal::load(&journal).unwrap().entries.is_empty());
}

/// Without a journal of a stream's limit nothing asks for the driver, which most PCs lack.
#[test]
fn recovery_leaves_other_journals_and_the_hosts_own_limit_alone() {
    use crate::radeon::Journal;
    let dir = tempfile::tempdir().unwrap();
    recover_frame_limit(dir.path()).unwrap();
    assert!(!dir.path().join(JOURNAL_FILE).exists());
    let entry = |session: &str| {
        serde_json::json!({"gpu": 0, "id": FRAME_LIMIT, "session": session, "user": "machine",
            "original": 0, "written": 60})
    };
    for session in ["tablet", FRAME_LIMIT_SESSION] {
        let journal: Journal =
            serde_json::from_value(serde_json::json!({"version": 1, "entries": [entry(session)]}))
                .unwrap();
        // Saved by this process, which is alive and still holds it.
        journal.save(&dir.path().join(JOURNAL_FILE)).unwrap();
        recover_frame_limit(dir.path()).unwrap();
        let left = Journal::load(&dir.path().join(JOURNAL_FILE)).unwrap();
        assert_eq!(left.entries.len(), 1, "{session}");
    }
}
