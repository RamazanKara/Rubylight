//! The PC's display follows a foldable from one screen to the other (control message 0x555E,
//! `rubylight_protocol::screen_change`, design 37).
//!
//! Three threads meet here and none of them waits for another while it holds the lock:
//!
//! * the **control thread** records requests and sends the answers,
//! * the **session loop** says whether the picture has the size the client reported, holds
//!   later size changes back while the display changes, and reports the first keyframe of the
//!   new desktop,
//! * the **display worker** ([`worker`]) changes the display, one change at a time.
//!
//! [`ScreenChanges`] is the mailbox between them: at most one change running and one request
//! waiting. Every request that is taken gets exactly one answer. A session that did not
//! negotiate the message has an empty mailbox, which takes nothing and answers nothing.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use rubylight_protocol::screen_change::{
    LAUNCH_PARAMETER, OTHER_PARAMETER, Outcome, Panel, Reason, Request, SCREEN_CHANGE_MESSAGE_TYPE,
    SERVERINFO_FIELD, SERVERINFO_VERSION, fits, parse_size,
};

pub mod desktop;
pub mod fence;
pub mod worker;

/// Width and height in pixels.
pub type Size = (u32, u32);

/// At most one mode change in this time. A way back does not wait for it.
pub const MIN_INTERVAL: Duration = Duration::from_secs(1);
/// How long a request waits for the picture to reach the size the client reported.
pub const PICTURE_WAIT: Duration = Duration::from_secs(2);

/// The two screens a launch names, the one it starts on first. `None` without a valid pair:
/// the launch goes on as any other.
pub fn launch_screens(
    enabled: Option<bool>,
    other: Option<(u16, u16)>,
    launch: Size,
) -> Option<[Size; 2]> {
    if enabled != Some(true) {
        return None;
    }
    let other = other?;
    let first = (u16::try_from(launch.0).ok()?, u16::try_from(launch.1).ok()?);
    fits(first, other).then_some([launch, (u32::from(other.0), u32::from(other.1))])
}

/// Whether a picture of this size shows a desktop of `screen` without bars: the same shape,
/// but for the rounding to even pixels.
pub fn shows(picture: Size, screen: Size) -> bool {
    let (long, short, screen_long, screen_short) = if screen.0 >= screen.1 {
        (picture.0, picture.1, screen.0, screen.1)
    } else {
        (picture.1, picture.0, screen.1, screen.0)
    };
    if long == 0 || short == 0 || screen_long == 0 {
        return false;
    }
    let expected = u64::from(long) * u64::from(screen_short) / u64::from(screen_long);
    expected.abs_diff(u64::from(short)) <= 2
}

/// A stream's screen changes. See the module.
#[derive(Default)]
pub struct ScreenChanges {
    /// An answer waits for the control loop, which reads this once a pass.
    answers: AtomicBool,
    /// The session loop should say what the picture is ([`Self::picture`]).
    asks_picture: AtomicBool,
    /// The session loop keeps the picture's size and rate as they are.
    holds_picture: AtomicBool,
    /// A picture of the new desktop is awaited ([`Self::submitted`]).
    awaits_keyframe: AtomicBool,
    /// The control thread takes no pointer positions and touches ([`Self::holds_input`]).
    holds_input: AtomicBool,
    inner: Mutex<Option<Machine>>,
    /// The display worker waits here for a picture.
    changed: Condvar,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

struct Machine {
    /// Panel A and panel B.
    screens: [Size; 2],
    /// The screen whose size the display was last proven to have.
    shown: Panel,
    /// The highest sequence taken, with its request, to tell a repeat from a conflict.
    newest: Option<Request>,
    waiting: Option<Waiting>,
    running: Option<Running>,
    /// A cancel that dropped the running change. It is answered once the display is back.
    cancelling: Option<u32>,
    answers: VecDeque<Outcome>,
    /// The answer to `newest`, sent again when the client repeats the request.
    answered: Option<Outcome>,
    changed_at: Option<Instant>,
    /// No further change on this stream, and why.
    closed: Option<Reason>,
    /// The stream is gone, and nobody reads an answer.
    ended: bool,
}

#[derive(Clone, Copy)]
struct Waiting {
    sequence: u32,
    panel: Panel,
    picture: Size,
    since: Instant,
    /// The session loop found the picture as the client reported it.
    seen: bool,
}

/// The change the display worker carries out.
#[derive(Clone, Copy)]
struct Running {
    sequence: u32,
    panel: Panel,
    picture: Size,
    /// Why it no longer stands: cancelled, or another request took its place.
    dropped: Option<Reason>,
    proof: Proof,
}

/// How far the first picture of the changed desktop has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Proof {
    NotAsked,
    /// Waits for a picture of this size.
    Wanted(Size),
    /// The encoder took one. Its keyframe is next.
    Encoding,
    Seen,
}

/// What the display worker does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    Nothing,
    /// Look again then.
    At(Instant),
    /// Change the display to this size. The change runs until [`ScreenChanges::finish`].
    Change(Size),
}

impl ScreenChanges {
    fn lock(&self) -> MutexGuard<'_, Option<Machine>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `act` on the machine, then publishes what the other threads read without the lock.
    fn with<R>(&self, act: impl FnOnce(&mut Machine) -> R) -> Option<R> {
        let mut inner = self.lock();
        let machine = inner.as_mut()?;
        let result = act(machine);
        let running = machine.running.is_some();
        let waiting = machine.waiting;
        self.answers
            .store(!machine.answers.is_empty(), Ordering::Release);
        self.asks_picture.store(
            !running && waiting.is_some_and(|w| !w.seen),
            Ordering::Release,
        );
        self.holds_picture.store(
            running || waiting.is_some_and(|w| w.seen),
            Ordering::Release,
        );
        self.awaits_keyframe.store(
            machine
                .running
                .is_some_and(|run| matches!(run.proof, Proof::Wanted(_) | Proof::Encoding)),
            Ordering::Release,
        );
        drop(inner);
        self.changed.notify_all();
        Some(result)
    }

    /// Starts taking requests for a display that shows `screens[0]` and also lists
    /// `screens[1]`. `wake` wakes the display worker and must not block.
    pub fn open(&self, screens: [Size; 2], wake: Arc<dyn Fn() + Send + Sync>) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
        *self.lock() = Some(Machine {
            screens,
            shown: Panel::A,
            newest: None,
            waiting: None,
            running: None,
            cancelling: None,
            answers: VecDeque::new(),
            answered: None,
            changed_at: None,
            closed: None,
            ended: false,
        });
    }

    /// No further change on this stream: requests are answered with `reason`. A change that is
    /// running goes back.
    pub fn close(&self, reason: Reason) {
        self.with(|m| m.close(reason));
        self.wake_worker();
    }

    /// The stream ends: nothing is answered any more, and a change that is running goes back.
    pub fn end(&self) {
        self.with(|m| {
            m.ended = true;
            m.close(Reason::OwnershipChanged);
            m.answers.clear();
        });
        self.wake_worker();
    }

    fn has_ended(&self) -> bool {
        self.lock().as_ref().is_none_or(|m| m.ended)
    }

    fn wake_worker(&self) {
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    // The control thread.

    /// Takes a 0x555E payload. False when it is not a request, or none is expected.
    pub fn on_payload(&self, now: Instant, payload: &[u8]) -> bool {
        let Some(request) = Request::decode(payload) else {
            return false;
        };
        let taken = self.with(|m| m.on_request(now, request)).is_some();
        if taken {
            self.wake_worker();
        }
        taken
    }

    /// Positions on the display mean nothing while its size changes: the control thread lets go
    /// of what it holds there, and drops new ones until this is over.
    pub fn holds_input(&self) -> bool {
        self.holds_input.load(Ordering::Acquire)
    }

    pub fn queued(&self) -> bool {
        self.answers.load(Ordering::Acquire)
    }

    /// The next answer to send.
    pub fn take(&self) -> Option<Outcome> {
        self.with(|m| m.answers.pop_front()).flatten()
    }

    // The session loop.

    pub fn asks_picture(&self) -> bool {
        self.asks_picture.load(Ordering::Acquire)
    }

    pub fn holds_picture(&self) -> bool {
        self.holds_picture.load(Ordering::Acquire)
    }

    pub fn awaits_keyframe(&self) -> bool {
        self.awaits_keyframe.load(Ordering::Acquire)
    }

    /// The picture is coded at `size`; `settled` once no size or rate change is under way.
    pub fn picture(&self, size: Size, settled: bool) {
        self.with(|m| m.picture(size, settled));
        self.wake_worker();
    }

    /// The encoder took a fresh picture of a desktop of `source` pixels.
    pub fn submitted(&self, source: Size) {
        self.with(|m| {
            if let Some(run) = &mut m.running
                && run.proof == Proof::Wanted(source)
            {
                run.proof = Proof::Encoding;
            }
        });
    }

    /// The encoder produced a keyframe.
    pub fn keyframe(&self) {
        self.with(|m| {
            if let Some(run) = &mut m.running
                && run.proof == Proof::Encoding
            {
                run.proof = Proof::Seen;
            }
        });
    }

    // The display worker.

    pub fn hold_input(&self, hold: bool) {
        self.holds_input.store(hold, Ordering::Release);
    }

    /// What to do now. A returned change is running from here on.
    pub fn due(&self, now: Instant) -> Due {
        self.with(|m| m.due(now)).unwrap_or(Due::Nothing)
    }

    /// Why the running change must not go on, if it must not.
    fn dropped(&self) -> Option<Reason> {
        match self.lock().as_ref().and_then(|m| m.running) {
            Some(run) => run.dropped,
            None => Some(Reason::OwnershipChanged),
        }
    }

    /// The change failed and goes back: what the client asks for from now on is a new one.
    fn drop_running(&self, reason: Reason) {
        self.with(|m| {
            if let Some(run) = &mut m.running {
                run.dropped.get_or_insert(reason);
            }
        });
    }

    /// Asks the session loop for the first picture of a desktop of `source` pixels.
    fn await_picture(&self, source: Size) {
        self.with(|m| {
            if let Some(run) = &mut m.running {
                run.proof = Proof::Wanted(source);
            }
        });
    }

    /// Waits for that picture's keyframe until `deadline`. The way `back` waits on although
    /// its change was dropped; nothing waits for a stream that ended. `stopping` runs without
    /// the lock.
    fn wait_picture(
        &self,
        deadline: Instant,
        back: bool,
        stopping: impl Fn() -> bool,
    ) -> Result<(), Unproven> {
        loop {
            let stop = stopping();
            let inner = self.lock();
            let Some((run, ended)) = inner.as_ref().and_then(|m| Some((m.running?, m.ended)))
            else {
                return Err(Unproven::StreamEnded);
            };
            let now = Instant::now();
            if run.proof == Proof::Seen && (back || run.dropped.is_none()) {
                return Ok(());
            }
            if ended || stop {
                return Err(Unproven::StreamEnded);
            }
            match run.dropped {
                Some(reason) if !back => return Err(Unproven::Dropped(reason)),
                _ if now < deadline => {}
                _ if run.proof == Proof::Encoding => return Err(Unproven::NoKeyframe),
                _ => return Err(Unproven::NoPicture),
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            drop(
                self.changed
                    .wait_timeout(inner, wait)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }

    /// The running change ended with the display as `after` says. `set` when Windows was asked
    /// to change it.
    fn finish(&self, now: Instant, result: Result<(), Reason>, after: After, set: bool) {
        self.with(|m| m.finish(now, result, after, set));
    }

    /// Answers the change as done, unless a request that came meanwhile dropped it: both under
    /// one lock, so none slips in between.
    fn commit(&self, now: Instant, shown: Size) -> Result<(), Reason> {
        self.with(|m| match m.running.and_then(|run| run.dropped) {
            Some(reason) => Err(reason),
            None => {
                m.finish(now, Ok(()), After::Shows(shown), true);
                Ok(())
            }
        })
        .unwrap_or(Err(Reason::OwnershipChanged))
    }
}

/// Why [`ScreenChanges::wait_picture`] saw no keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unproven {
    Dropped(Reason),
    StreamEnded,
    NoPicture,
    /// A picture went into the encoder and none came out.
    NoKeyframe,
}

/// The display once a change ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    /// Proven to show this size.
    Shows(Size),
    /// Not touched, and not looked at.
    Unread,
    /// Changed, and nobody can say to what. The stream makes no further change.
    Lost,
}

impl Machine {
    fn size(&self, panel: Panel) -> Size {
        self.screens[panel as usize]
    }

    fn answer(&mut self, sequence: u32, reason: Reason, display: Option<Panel>) {
        let display = display.and_then(|panel| {
            let (width, height) = self.size(panel);
            Some((
                panel,
                u16::try_from(width).ok()?,
                u16::try_from(height).ok()?,
            ))
        });
        let outcome = Outcome {
            sequence,
            reason,
            display,
        };
        if self.newest.is_some_and(|r| r.sequence() == sequence) {
            self.answered = Some(outcome);
        }
        if !self.ended {
            self.answers.push_back(outcome);
        }
    }

    /// Answers a request that never reached the display.
    fn turn_away(&mut self, sequence: u32, reason: Reason) {
        let known = self.running.is_none() && self.closed != Some(Reason::RollbackUnverified);
        self.answer(sequence, reason, known.then_some(self.shown));
    }

    fn on_request(&mut self, now: Instant, request: Request) {
        if let Some(newest) = self.newest {
            if request.sequence() < newest.sequence() {
                return;
            }
            if request.sequence() == newest.sequence() {
                // Its answer may be lost with the connection's last packets: say it again.
                // One that is still being worked on, or a conflicting one, gets none.
                if request == newest
                    && let Some(answered) = self.answered
                    && !self.ended
                    && !self.answers.contains(&answered)
                {
                    self.answers.push_back(answered);
                }
                return;
            }
        }
        self.newest = Some(request);
        self.answered = None;
        let displaced = match request {
            Request::Select { .. } => Reason::Superseded,
            Request::Cancel { .. } => Reason::Cancelled,
        };
        if let Some(waiting) = self.waiting.take() {
            self.turn_away(waiting.sequence, displaced);
        }
        if let Some(cancel) = self.cancelling.take() {
            self.turn_away(cancel, displaced);
        }
        if let Some(reason) = self.closed {
            return self.turn_away(request.sequence(), reason);
        }
        match request {
            Request::Cancel { sequence } => {
                if let Some(run) = &mut self.running {
                    run.dropped.get_or_insert(displaced);
                    self.cancelling = Some(sequence);
                } else {
                    self.turn_away(sequence, Reason::Cancelled);
                }
            }
            Request::Select {
                sequence,
                panel,
                width,
                height,
            } => {
                let picture = (u32::from(width), u32::from(height));
                if let Some(run) = &mut self.running {
                    if run.dropped.is_none() && run.panel == panel && run.picture == picture {
                        // The change under way is the one it asks for.
                        let replaced = std::mem::replace(&mut run.sequence, sequence);
                        return self.turn_away(replaced, displaced);
                    }
                    run.dropped.get_or_insert(displaced);
                }
                self.waiting = Some(Waiting {
                    sequence,
                    panel,
                    picture,
                    since: now,
                    seen: false,
                });
            }
        }
    }

    fn picture(&mut self, size: Size, settled: bool) {
        let Some(waiting) = self.waiting.filter(|w| !w.seen && self.running.is_none()) else {
            return;
        };
        if !settled {
            return;
        }
        if size == waiting.picture && shows(size, self.size(waiting.panel)) {
            self.waiting = Some(Waiting {
                seen: true,
                ..waiting
            });
        } else {
            self.waiting = None;
            self.turn_away(waiting.sequence, Reason::VideoMismatch);
        }
    }

    fn due(&mut self, now: Instant) -> Due {
        let Some(waiting) = self.waiting.filter(|_| self.running.is_none()) else {
            return Due::Nothing;
        };
        if !waiting.seen {
            let until = waiting.since + PICTURE_WAIT;
            if now < until {
                return Due::At(until);
            }
            self.waiting = None;
            self.turn_away(waiting.sequence, Reason::VideoMismatch);
            return Due::Nothing;
        }
        // A display that has the size already is only looked at.
        if waiting.panel != self.shown
            && let Some(next) = self.changed_at.map(|at| at + MIN_INTERVAL)
            && now < next
        {
            return Due::At(next);
        }
        self.waiting = None;
        self.running = Some(Running {
            sequence: waiting.sequence,
            panel: waiting.panel,
            picture: waiting.picture,
            dropped: None,
            proof: Proof::NotAsked,
        });
        Due::Change(self.size(waiting.panel))
    }

    fn finish(&mut self, now: Instant, result: Result<(), Reason>, after: After, set: bool) {
        let Some(run) = self.running.take() else {
            return;
        };
        if set {
            self.changed_at = Some(now);
        }
        let shown = match after {
            After::Shows(size) => {
                let panel = [Panel::A, Panel::B]
                    .into_iter()
                    .find(|&panel| self.size(panel) == size);
                self.shown = panel.unwrap_or(self.shown);
                panel
            }
            After::Unread => None,
            After::Lost => {
                self.closed = Some(Reason::RollbackUnverified);
                None
            }
        };
        let reason = match (after, result) {
            // A display nobody can vouch for is the news, whatever the request came to.
            (After::Lost, _) => Reason::RollbackUnverified,
            (_, Ok(())) => Reason::Applied,
            (_, Err(reason)) => reason,
        };
        self.answer(run.sequence, reason, shown);
        if let Some(cancel) = self.cancelling.take() {
            self.answer(cancel, Reason::Cancelled, shown);
        }
        if let Some(reason) = self.closed
            && let Some(waiting) = self.waiting.take()
        {
            self.turn_away(waiting.sequence, reason);
        }
        if let Some(waiting) = &mut self.waiting {
            // The session loop is asked about its picture only from now on.
            waiting.since = now;
        }
    }

    fn close(&mut self, reason: Reason) {
        let reason = *self.closed.get_or_insert(reason);
        if let Some(waiting) = self.waiting.take() {
            self.turn_away(waiting.sequence, reason);
        }
        if let Some(run) = &mut self.running {
            run.dropped.get_or_insert(reason);
        }
    }
}

#[cfg(test)]
mod tests;
