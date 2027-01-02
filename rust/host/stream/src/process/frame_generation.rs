//! Lossless Scaling for the running app: started with its game, or turned on while the game runs.
use super::{RunningApp, focus::game_trees};
use crate::lossless::{Cause, Game, Session, Told};
use butterpollo_media_policy::lossless::Options;
use butterpollo_session::{state::App, steam::Process};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

/// While it stands, the app's saved choice of generated frames does not run in its current game
/// (`crate::frame_generation::Switch::waits`). It goes with the running app.
pub(crate) struct Waits {
    slot: Arc<AtomicU32>,
    app: u32,
}
impl Waits {
    pub(crate) fn new(slot: &Arc<AtomicU32>, app: u32) -> Self {
        slot.store(app, Ordering::Release);
        Self {
            slot: slot.clone(),
            app,
        }
    }
}
impl Drop for Waits {
    fn drop(&mut self) {
        // Another game may wait by now.
        let _ = self
            .slot
            .compare_exchange(self.app, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
}

impl RunningApp {
    /// Whether Lossless Scaling may work on this app at all: it plays a game, and for the person
    /// streaming it. It scales the window in front, so a background game stays without it.
    pub(crate) fn takes_generated_frames(&self) -> bool {
        !self.background
            && !self.playnite_fullscreen
            && !self.playcaddy_fullscreen
            && self.deferred.is_none()
            && !self.is_desktop()
    }
    /// Names the game's folder once it is known.
    fn game_folder(&self, app: &App) -> Box<dyn Fn() -> Option<String> + Send> {
        if let Some(launch) = &self.playnite {
            return Box::new(launch.folder());
        }
        let folder = app
            .extra
            .get("steam-install-dir")
            .or_else(|| app.extra.get("launcher-install-dir"))
            .and_then(serde_json::Value::as_str)
            .filter(|folder| !folder.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| (!self.working.is_empty()).then(|| self.working.clone()));
        Box::new(move || folder.clone())
    }
    /// Starts Lossless Scaling with the game: `baseline` is what ran before its launch.
    pub(super) fn launch_lossless(
        &mut self,
        app: &App,
        options: Options,
        program: String,
        baseline: Vec<Process>,
        told: Told,
    ) {
        let game = Game {
            baseline,
            root_pid: self.child.as_ref().map_or(0, |child| child.pid),
            folder: self.game_folder(app),
            running: false,
        };
        self.lossless = Some(Session::start(options, program, game, told));
    }
    /// Starts Lossless Scaling for the game that runs already, among `processes`
    /// ([`super::session_processes`]). False when the host does not know the game's process.
    pub(crate) fn start_lossless(
        &mut self,
        app: &App,
        options: Options,
        program: String,
        processes: Vec<Process>,
        told: Told,
    ) -> bool {
        let owned = self.owned_processes(&processes).unwrap_or_default();
        let game = game_trees(&owned, &processes);
        let Some(&first) = game.first() else {
            return false;
        };
        let game = Game {
            baseline: processes
                .into_iter()
                .filter(|process| !game.contains(&process.pid))
                .collect(),
            root_pid: self.child.as_ref().map_or(first, |child| child.pid),
            folder: self.game_folder(app),
            running: true,
        };
        self.lossless = Some(Session::start(options, program, game, told));
        true
    }
    #[cfg(all(test, any(windows, target_os = "linux")))]
    pub(crate) fn set_lossless(&mut self, session: Session) {
        self.lossless = Some(session);
    }
    pub(crate) fn lossless(&self) -> Option<&Session> {
        self.lossless.as_ref()
    }
    /// Lossless Scaling, for the caller to end outside the `current_app` lock: closing it takes
    /// seconds.
    pub(crate) fn take_lossless(&mut self) -> Option<Session> {
        self.lossless.take()
    }
    /// Whether the saved choice of generated frames waits for the game's next start.
    pub(crate) fn set_frame_generation_waits(&mut self, waits: Option<Waits>) {
        // The old one goes first: it would take the new one's mark with it.
        self.frame_generation_waits = None;
        self.frame_generation_waits = waits;
    }
    pub(crate) fn frame_generation_waits(&self) -> bool {
        self.frame_generation_waits.is_some()
    }
    pub(crate) fn frame_generation_failed(&self) -> Option<Cause> {
        self.frame_generation_failed
    }
    pub(crate) fn set_frame_generation_failed(&mut self, cause: Option<Cause>) {
        self.frame_generation_failed = cause;
    }
    /// Whether the switch in the stream's menu still has to show that it worked.
    pub(crate) fn frame_generation_asked(&self) -> bool {
        self.frame_generation_asked
    }
    pub(crate) fn set_frame_generation_asked(&mut self, asked: bool) {
        self.frame_generation_asked = asked;
    }
}
