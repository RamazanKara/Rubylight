//! A running game, and one that Pause and play has paused, without any process.

use super::*;
use crate::state::test_support::Fixture;

pub fn first(f: &Fixture, owner: &str) -> String {
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("quick_suspend".into(), "manual".into());
    let mut game = RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
    game.owner = owner.into();
    let generation = game.generation.clone();
    *f.host.current_app.lock().unwrap() = Some(game);
    generation
}

pub fn initially_paused(f: &Fixture) -> String {
    let generation = first(f, "phone");
    seed_pause(f, &generation);
    generation
}

pub fn seed_pause(f: &Fixture, generation: &str) {
    let mut slot = f.host.quick_suspend.lock();
    let saved = Journal::new(suspend_watch::me(), "First game", 123);
    journal::save(&f.host.directory, &saved).unwrap();
    *slot = Some(Suspended {
        complete: true,
        journal: saved,
        count: 1,
        by: "Phone".into(),
        generation: generation.to_owned(),
    });
    f.host.quick_suspend.changed(&slot);
}

/// The journal that would resume the paused game after a crash.
pub fn journal_exists(f: &Fixture) -> bool {
    journal::path(&f.host.directory).exists()
}
