//! Test doubles of a launch: the gate that looks for a signed-in Windows session, and a running app.

use crate::{
    process::RunningApp,
    state::{Session, Shared, test_support::Fixture},
};
use anyhow::{Result, bail};

thread_local! {
    pub static SESSION_ERROR: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

pub fn ensure_streaming_session() -> Result<()> {
    match SESSION_ERROR.get() {
        Some(message) => bail!(message),
        None => Ok(()),
    }
}

/// A running game of `owner`.
pub fn running_app(f: &Fixture, owner: &str) {
    running_desktop(f, owner);
    f.host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .mark_launching();
}

/// The Desktop entry, streamed or left by `owner`.
pub fn running_desktop(f: &Fixture, owner: &str) {
    let app = f.host.apps.read().unwrap()[0].clone();
    let mut running = RunningApp::with_environment(&app, Default::default()).unwrap();
    running.owner = owner.into();
    *f.host.current_app.lock().unwrap() = Some(running);
}

/// Mirror a real worker exit, including the notification for wait_for_teardown.
pub fn finish_on_stop(
    host: &Shared,
    stream: &std::sync::Arc<Session>,
) -> std::thread::JoinHandle<()> {
    use std::time::{Duration, Instant};
    let (host, stream) = (host.clone(), stream.clone());
    std::thread::spawn(move || {
        let start = Instant::now();
        while !stream.stopping() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(stream.stopping());
        let mut sessions = host.sessions.lock().unwrap();
        sessions.begin_teardown(&stream);
        sessions.end_teardown(&stream.launch.id);
    })
}
