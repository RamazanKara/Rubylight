//! One background game from its launch to its end. The platform sits behind
//! three small traits; this module decides what happens and in which order:
//!
//! * The game starts only after picture, sound and controllers are proven
//!   for this very start, in the Windows session opened for it.
//! * A proof ends with its stream. A device that returns needs new ones.
//! * When something is lost, delivery stops before anything else happens.
//! * The pad goes before its session does: Windows may reuse the number.
//! * Nothing here can start a second copy, or hand the game to a device
//!   other than the one that launched it.

use super::refusal::{End, Refusal};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a launched device may take to connect.
pub const CONNECT: Duration = crate::session::LAUNCH_WAIT;
/// The whole start, below the 120 s a client waits for its answer.
pub const START: Duration = Duration::from_secs(90);
/// How long a game runs on without its device.
pub const PAUSE: Duration = Duration::from_secs(600);
/// A sign-out takes seconds, and a helper that hangs is ended by then. What
/// is still open after this time needs somebody at the PC.
const STUCK: Duration = Duration::from_secs(60);

/// One start of one game, in the Windows session opened for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub play: u64,
    pub session: u32,
}

/// Evidence for one part, issued by whoever observed it. It says what it is
/// about, so evidence of another start or session never counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    about: Stage,
    id: u64,
}

impl Lease {
    pub fn new(about: Stage, id: u64) -> Self {
        Self { about, id }
    }

    pub fn id(self) -> u64 {
        self.id
    }
}

#[derive(Clone, Copy)]
struct Proof {
    picture: Lease,
    sound: Lease,
    pad: Lease,
}

/// Who asked for which game. The host resolved both from its own records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub device: String,
    pub app: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    Running,
    Exited,
    /// Its worker or Windows session is gone or can't be verified.
    Lost,
}

/// The separate Windows session with its worker and the one approved game.
pub trait Desk {
    /// Open a new Windows session and return its number. `seat` must be
    /// called with it before the worker first looks at its devices, and an
    /// error from it ends the start.
    fn open(
        &mut self,
        play: u64,
        want: &Want,
        until: Instant,
        seat: &mut dyn FnMut(u32) -> Result<(), Refusal>,
    ) -> Result<u32, Refusal>;
    /// Prove that capture and input reach this session and never the PC's.
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal>;
    fn current(&mut self, lease: Lease) -> bool;
    /// Start the approved game and wait for its window. `go` is asked again
    /// right before the game's first instruction.
    fn start_game(
        &mut self,
        at: Stage,
        until: Instant,
        go: &dyn Fn() -> bool,
    ) -> Result<(), Refusal>;
    fn game(&mut self, at: Stage) -> Game;
    /// Close the game and sign its session out. Also after a partial start,
    /// and again after a failure. True once Windows confirms it is gone.
    fn close(&mut self, play: u64) -> bool;
}

/// Where the game's sound goes, on both sides of the session.
pub trait Sound {
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal>;
    fn current(&mut self, lease: Lease) -> bool;
}

/// One pad that only the game's Windows session can read.
pub trait Pads {
    /// Whether this PC can make such a pad at all. Opens nothing.
    fn available(&self) -> Result<(), Refusal> {
        Ok(())
    }
    fn plug(&mut self, at: Stage) -> Result<(), Refusal>;
    /// Prove that the session reads this pad and no other controller.
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal>;
    fn current(&mut self, lease: Lease) -> bool;
    /// Let go of every button and stick. The pad stays. The gate is shut by
    /// now: take the lock under which input checks its pass, so no event
    /// that passed the check can land after this.
    fn release(&mut self);
    /// Release and remove the pad. Nothing to do without one.
    fn unplug(&mut self);
}

/// Shuts delivery from any thread, without waiting for the state below.
#[derive(Clone, Default)]
pub struct Gate(Arc<Counts>);

#[derive(Default)]
struct Counts {
    /// The number of the only valid pass.
    pass: AtomicU64,
    /// How often somebody outside ended what runs or starts.
    stops: AtomicU64,
}

impl Gate {
    /// The only valid pass from now on. Every earlier one ends.
    pub(super) fn begin(&self) -> Pass {
        Pass {
            gate: self.0.clone(),
            number: self.0.pass.fetch_add(1, Ordering::AcqRel).wrapping_add(1),
        }
    }

    pub(super) fn shut(&self) {
        self.0.pass.fetch_add(1, Ordering::AcqRel);
    }

    /// End what plays, and every start that already looked at [`Self::since`].
    pub fn stop(&self) {
        // First, so whoever begins a pass after this one ends sees the stop.
        self.0.stops.fetch_add(1, Ordering::AcqRel);
        self.shut();
    }

    /// Taken before a start checks anything. A pass alone says nothing about
    /// a stop that came before it was made.
    pub fn since(&self) -> Since {
        Since {
            gate: self.0.clone(),
            stops: self.0.stops.load(Ordering::Acquire),
        }
    }
}

/// Holds until somebody stops the background games.
#[derive(Clone)]
pub struct Since {
    gate: Arc<Counts>,
    stops: u64,
}

impl Since {
    pub fn holds(&self) -> bool {
        self.gate.stops.load(Ordering::Acquire) == self.stops
    }
}

/// Permission to deliver one stream's picture, sound and input.
#[derive(Clone)]
pub struct Pass {
    gate: Arc<Counts>,
    number: u64,
}

impl Pass {
    pub fn holds(&self) -> bool {
        self.gate.pass.load(Ordering::Acquire) == self.number
    }
}

enum Phase {
    /// The device has its answer and connects.
    Waiting {
        launch: String,
        until: Instant,
    },
    Playing {
        launch: String,
    },
    Paused {
        until: Instant,
    },
}

impl Phase {
    fn launch(&self) -> Option<&str> {
        match self {
            Self::Waiting { launch, .. } | Self::Playing { launch } => Some(launch),
            Self::Paused { .. } => None,
        }
    }
}

struct Play {
    at: Stage,
    want: Want,
    phase: Phase,
    /// Valid while a stream may use it.
    pass: Pass,
    proof: Option<Proof>,
    /// Watched while nobody plays too: the game keeps making sound.
    sound: Lease,
    /// The last look at the game failed.
    unsure: bool,
}

enum State {
    Idle,
    Open(Play),
    /// Windows has not confirmed the end. Nothing else may start.
    Closing {
        play: u64,
        device: String,
        since: Instant,
        /// It is in the log that this takes too long.
        told: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Connecting,
    Playing,
    Paused,
    Closing,
}

/// What the console lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub device: String,
    /// `None` once only the clean-up is left.
    pub app: Option<u32>,
    pub step: Step,
    /// It doesn't close by itself any more.
    pub stuck: bool,
}

/// The one background game of this PC.
pub struct Plays<D, S, P> {
    desk: D,
    sound: S,
    pads: P,
    clock: Box<dyn Fn() -> Instant + Send>,
    gate: Gate,
    state: State,
    next: u64,
    /// Why the last stream ended, for the thread that still carries it.
    ended: Option<(String, End)>,
}

fn permitted(pass: &Pass, allowed: &dyn Fn() -> bool) -> Result<(), Refusal> {
    if !pass.holds() {
        return Err(Refusal::Cancelled);
    }
    allowed().then_some(()).ok_or(Refusal::NotAllowed)
}

fn about(lease: Lease, at: Stage, refusal: Refusal) -> Result<Lease, Refusal> {
    (lease.about == at && lease.id != 0)
        .then_some(lease)
        .ok_or(refusal)
}

impl<D: Desk, S: Sound, P: Pads> Plays<D, S, P> {
    pub fn new(desk: D, sound: S, pads: P) -> Self {
        Self::with_clock(desk, sound, pads, Box::new(Instant::now))
    }

    pub fn with_clock(desk: D, sound: S, pads: P, clock: Box<dyn Fn() -> Instant + Send>) -> Self {
        Self {
            desk,
            sound,
            pads,
            clock,
            gate: Gate::default(),
            state: State::Idle,
            next: 1,
            ended: None,
        }
    }

    pub fn gate(&self) -> Gate {
        self.gate.clone()
    }

    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn desk(&mut self) -> &mut D {
        &mut self.desk
    }

    pub fn status(&self) -> Option<Status> {
        Some(match &self.state {
            State::Idle => return None,
            State::Open(play) => Status {
                device: play.want.device.clone(),
                app: Some(play.want.app),
                step: match play.phase {
                    Phase::Waiting { .. } => Step::Connecting,
                    Phase::Playing { .. } => Step::Playing,
                    Phase::Paused { .. } => Step::Paused,
                },
                stuck: false,
            },
            State::Closing { device, since, .. } => Status {
                device: device.clone(),
                app: None,
                step: Step::Closing,
                stuck: (self.clock)().saturating_duration_since(*since) >= STUCK,
            },
        })
    }

    /// Whether this launch could begin now. Opens and changes nothing.
    pub fn check(&self, want: &Want) -> Result<(), Refusal> {
        match &self.state {
            State::Idle => self.pads.available(),
            State::Closing { .. } => Err(Refusal::Closing),
            State::Open(play) if play.want.device != want.device => Err(Refusal::OtherPlayer),
            State::Open(play) if play.want.app != want.app => Err(Refusal::OtherGame),
            State::Open(_) => Ok(()),
        }
    }

    /// Start the game for `launch`, or let its device back into it. Blocks
    /// until the game can be streamed. `allowed` reads the device's right
    /// to start apps, and is asked again before every step that opens more.
    pub fn launch(
        &mut self,
        want: Want,
        launch: &str,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        self.tick();
        self.begin(want, launch, allowed)
    }

    /// [`Self::launch`] for a caller that just looked after the game itself,
    /// and holds the same lock since.
    pub fn begin(
        &mut self,
        want: Want,
        launch: &str,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        self.check(&want)?;
        if self.busy() {
            return self.go_on(launch, allowed);
        }
        let play = self.next;
        self.next += 1;
        let pass = self.gate.begin();
        match self.bring_up(play, &want, &pass, allowed) {
            Ok((at, proof)) => {
                self.state = State::Open(Play {
                    at,
                    want,
                    phase: self.waiting(launch),
                    pass,
                    sound: proof.sound,
                    proof: Some(proof),
                    unsure: false,
                });
                Ok(())
            }
            Err(refusal) => {
                self.close(play, want.device);
                Err(refusal)
            }
        }
    }

    fn waiting(&self, launch: &str) -> Phase {
        Phase::Waiting {
            launch: launch.to_owned(),
            until: (self.clock)() + CONNECT,
        }
    }

    fn bring_up(
        &mut self,
        play: u64,
        want: &Want,
        pass: &Pass,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(Stage, Proof), Refusal> {
        let until = (self.clock)() + START;
        let go = || permitted(pass, allowed);
        go()?;
        let mut seated = None;
        let pads = &mut self.pads;
        let session = self.desk.open(play, want, until, &mut |session: u32| {
            go()?;
            if matches!(session, 0 | u32::MAX) || seated.is_some() {
                return Err(Refusal::Session);
            }
            let at = Stage { play, session };
            pads.plug(at)?;
            seated = Some(at);
            Ok(())
        })?;
        // A worker that looked at its devices without the pad proves nothing.
        let at = seated
            .filter(|at| at.session == session)
            .ok_or(Refusal::Session)?;
        go()?;
        let proof = self.prove(at)?;
        go()?;
        if (self.clock)() >= until {
            return Err(Refusal::TooSlow);
        }
        self.desk.start_game(at, until, &|| go().is_ok())?;
        self.recheck(&proof)?;
        go()?;
        Ok((at, proof))
    }

    fn prove(&mut self, at: Stage) -> Result<Proof, Refusal> {
        let proof = Proof {
            picture: about(self.desk.prove(at)?, at, Refusal::Picture)?,
            sound: about(self.sound.prove(at)?, at, Refusal::Sound)?,
            pad: about(self.pads.prove(at)?, at, Refusal::Controllers)?,
        };
        // The first can be stale by the time the last is there.
        self.recheck(&proof)?;
        Ok(proof)
    }

    fn recheck(&mut self, proof: &Proof) -> Result<(), Refusal> {
        if !self.desk.current(proof.picture) {
            return Err(Refusal::Picture);
        }
        if !self.sound.current(proof.sound) {
            return Err(Refusal::Sound);
        }
        if !self.pads.current(proof.pad) {
            return Err(Refusal::Controllers);
        }
        Ok(())
    }

    /// The device that launched the running game is back.
    fn go_on(&mut self, launch: &str, allowed: &dyn Fn() -> bool) -> Result<(), Refusal> {
        // A stream it left behind gives way first.
        self.pause(End::Left);
        let State::Open(play) = &self.state else {
            return Err(Refusal::Closing);
        };
        let at = play.at;
        let pass = self.gate.begin();
        let proven = permitted(&pass, allowed)
            .and_then(|()| self.prove(at))
            .and_then(|proof| permitted(&pass, allowed).map(|()| proof));
        let proof = match proven {
            Ok(proof) => proof,
            Err(refusal) => {
                self.gate.shut();
                self.pads.release();
                if !refusal.spares_the_game() {
                    self.end(End::SessionLost);
                }
                return Err(refusal);
            }
        };
        let phase = self.waiting(launch);
        let State::Open(play) = &mut self.state else {
            return Err(Refusal::Closing);
        };
        play.sound = proof.sound;
        play.proof = Some(proof);
        play.pass = pass;
        play.phase = phase;
        Ok(())
    }

    /// `launch`'s stream begins. The pass is good for this stream alone.
    pub fn attach(&mut self, launch: &str) -> Result<(Stage, Pass), End> {
        self.tick();
        if let State::Open(play) = &mut self.state
            && matches!(&play.phase, Phase::Waiting { launch: expected, .. } if expected == launch)
            && play.proof.is_some()
            && play.pass.holds()
        {
            play.phase = Phase::Playing {
                launch: launch.to_owned(),
            };
            return Ok((play.at, play.pass.clone()));
        }
        Err(self.reason(launch))
    }

    /// `launch`'s stream is over, or its worker stopped answering. Finds
    /// out why, and keeps the game only where that is safe. A stream that
    /// another one already replaced changes nothing.
    pub fn detach(&mut self, launch: &str) -> End {
        self.tick();
        if matches!(&self.state, State::Open(play) if play.phase.launch() == Some(launch)) {
            self.pause(End::Left);
        }
        self.reason(launch)
    }

    fn reason(&self, launch: &str) -> End {
        self.ended
            .as_ref()
            .filter(|(ended, _)| ended == launch)
            .map_or(End::Left, |(_, end)| *end)
    }

    /// Look after the running game. Call regularly, also while nobody plays.
    pub fn tick(&mut self) {
        let now = (self.clock)();
        let (at, sound, proof, shut, paused, due) = match &mut self.state {
            State::Idle => return,
            State::Closing {
                play, since, told, ..
            } => {
                if self.desk.close(*play) {
                    self.state = State::Idle;
                } else if !*told && now.saturating_duration_since(*since) >= STUCK {
                    *told = true;
                    tracing::warn!("a background game doesn't close, only a sign-out helps");
                }
                return;
            }
            State::Open(play) => (
                play.at,
                play.sound,
                play.proof,
                play.proof.is_some() && !play.pass.holds(),
                matches!(play.phase, Phase::Paused { .. }),
                match play.phase {
                    Phase::Waiting { until, .. } | Phase::Paused { until } => now >= until,
                    Phase::Playing { .. } => false,
                },
            ),
        };
        match self.examine(at, sound, proof) {
            Some(End::ControllersChanged) => self.pause(End::ControllersChanged),
            Some(end) => self.end(end),
            None if shut => self.pause(End::Interrupted),
            None if due && paused => self.end(End::PausedTooLong),
            None if due => self.pause(End::Left),
            None => {}
        }
    }

    /// What is broken, worst first.
    fn examine(&mut self, at: Stage, sound: Lease, proof: Option<Proof>) -> Option<End> {
        let game = self.desk.game(at);
        if game == Game::Exited {
            return Some(End::GameClosed);
        }
        // Closing the game loses what it has not saved, so one failed look
        // is not enough. The proofs below still end it at once.
        if let State::Open(play) = &mut self.state
            && std::mem::replace(&mut play.unsure, game == Game::Lost)
            && play.unsure
        {
            return Some(End::SessionLost);
        }
        if proof.is_some_and(|proof| !self.desk.current(proof.picture)) {
            return Some(End::SessionLost);
        }
        if !self.sound.current(sound) {
            return Some(End::SoundLost);
        }
        let proof = proof?;
        (!self.pads.current(proof.pad)).then_some(End::ControllersChanged)
    }

    /// Stop delivery and input. The game stays, with a pad nobody holds.
    fn pause(&mut self, end: End) {
        let State::Open(play) = &mut self.state else {
            return;
        };
        self.gate.shut();
        self.pads.release();
        play.proof = None;
        if let Some(launch) = play.phase.launch() {
            self.ended = Some((launch.to_owned(), end));
            play.phase = Phase::Paused {
                until: (self.clock)() + PAUSE,
            };
        }
    }

    /// Quit from the device that launched the game. False for any other.
    pub fn quit(&mut self, device: &str) -> bool {
        let mine = self.status().is_some_and(|now| now.device == device);
        if mine {
            self.stop(End::Quit);
        }
        mine
    }

    /// The PC's owner, or the host itself, ends the game.
    pub fn stop(&mut self, end: End) {
        match self.state {
            State::Idle => {}
            State::Open(_) => self.end(end),
            State::Closing { .. } => self.tick(),
        }
    }

    fn end(&mut self, end: End) {
        // Nothing may flow while the state changes hands.
        self.gate.shut();
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Open(play) => {
                if let Some(launch) = play.phase.launch() {
                    self.ended = Some((launch.to_owned(), end));
                }
                self.close(play.at.play, play.want.device);
            }
            other => self.state = other,
        }
    }

    fn close(&mut self, play: u64, device: String) {
        self.gate.shut();
        self.pads.unplug();
        self.state = if self.desk.close(play) {
            State::Idle
        } else {
            State::Closing {
                play,
                device,
                since: (self.clock)(),
                told: false,
            }
        };
    }
}

impl<D, S, P> Drop for Plays<D, S, P> {
    fn drop(&mut self) {
        self.gate.shut();
    }
}

#[cfg(test)]
mod tests;
