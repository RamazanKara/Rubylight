//! A stream may choose the main display while keeping the desktop's relative placement, or be the
//! only display.
//!
//! A helper process (`--hold-main-display ID` or `--hold-only-display ID`, see `helper.rs`) makes
//! the change. macOS undoes it when the helper ends, and the helper ends with the host, even after
//! a crash.
//!
//! For the only display, the others repeat the stream's in black: no pointer, window or dialog can
//! be there, and nobody in the room sees the stream. Switching them off needs a private call, and
//! macOS leaves them off when the process that made it dies. It drops the repeating and the black
//! together when a display leaves or the screens sleep, and only the black when one arrives or gets
//! its colour profile. The helper looks after the black. It doesn't get to see displays come and
//! go, so the host watches those.
//!
//! Only a stream that starts or returns becomes the main or only display, and only when no other
//! one is. Nothing that happens later puts a screen away for a stream nobody watches.
//!
//! macOS remembers an arrangement for each set of displays. One that arrives meanwhile makes a new
//! set, remembered with the repeating in it, which then outlives the helper. So another helper
//! (`--part-from-display ID`) parts the displays for good when the stream ends, and, after a crash,
//! when a stream with another layout starts.

use crate::{
    display,
    helper::{self, Helper},
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::topology::Position;
use objc2_core_graphics::{
    CGConfigureDisplayMirrorOfDisplay, CGConfigureDisplayOrigin, CGConfigureOption,
    CGDisplayBounds, CGDisplayMirrorsDisplay, CGDisplayVendorNumber, CGError, CGMainDisplayID,
};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const WATCH: Duration = Duration::from_millis(250);
/// How long after a login or the stream's start macOS may still put its own arrangement back.
const SETTLE: Duration = Duration::from_secs(10);
/// A display macOS does not make the main one is tried again less and less often, up to this.
const LONGEST_WATCH: Duration = Duration::from_secs(5);
/// Right of every other display.
const FAR: i32 = 30_000;
/// For the helper's answer and the new main display together.
const HELPER_BUDGET: Duration = Duration::from_secs(3);
/// macOS sometimes accepts the change and never makes it, seen when a stream starts right after
/// another one. A new helper then gets it at once, so it is asked again after this long.
const ATTEMPT: Duration = Duration::from_secs(1);
/// How often a helper that ended by itself is replaced in one stream.
const REPLACEMENTS: u8 = 3;
const KEEPS_COMING: u8 = REPLACEMENTS + 1;
/// How long macOS takes to undo the changes of a helper that ended. About 0.3 seconds were seen.
const UNDONE: Duration = Duration::from_millis(600);
/// How often the helper looks whether the other displays are still black.
const LOOK: Duration = Duration::from_millis(20);
/// After so many looks, a second, at a display that stays lit it is asked once in as many: it has
/// left, or macOS refuses.
const LOOKS_IN_A_ROW: u32 = 50;

struct Active {
    target: String,
    /// Its CoreGraphics id when it was last made the main one.
    id: u32,
    /// The other displays go away too.
    only: bool,
    before: Before,
    away: Away,
    /// None when the stream's display was the main one already.
    helper: Option<Helper>,
    /// The displays that helper keeps black.
    dark: Vec<u32>,
    /// How often a helper ended by itself.
    ended: u8,
    /// Each stream on this display, and whether it asked to be on the only one.
    users: Vec<bool>,
    /// Dropping it ends the watch.
    _watch: mpsc::Sender<()>,
}

/// What the user set up among the real displays before the stream.
#[derive(Clone, Default, Debug, PartialEq)]
struct Before {
    /// The main one, or 0.
    main: u32,
    /// Those that repeated another one, and which.
    repeating: Vec<(u32, u32)>,
}

impl Before {
    /// As it is now. When the stream's display came up as the main one, `main` was it earlier.
    fn now(main: u32) -> Self {
        let displays = others(true, 0).unwrap_or_default();
        let pairs = displays.iter().map(|&id| (id, CGDisplayMirrorsDisplay(id)));
        Self {
            main: Some(CGMainDisplayID())
                .filter(|id| displays.contains(id))
                .unwrap_or(main),
            repeating: pairs.filter(|(_, to)| displays.contains(to)).collect(),
        }
    }
}

/// The helper process: makes the first display the main one until the host closes its standard
/// input. The others repeat it in black.
pub fn hold_main_display(displays: &[u32]) -> Result<()> {
    let (&main, others) = displays.split_first().context("no display")?;
    let mut lit = vec![0; others.len()];
    let mut darken = || {
        for (&id, lit) in others.iter().zip(&mut lit) {
            if crate::cg::dark(id) {
                *lit = 0;
                continue;
            }
            if asks_again(*lit) {
                crate::cg::darken(id);
            }
            *lit = lit.saturating_add(1);
        }
    };
    // Before the change too: the other displays show none of it.
    darken();
    helper::answer(make_main(main, others).map(|()| darken()))?;
    helper::until_the_host_ends((!others.is_empty()).then_some(LOOK), darken);
    Ok(())
}

/// Whether a display that was lit at the last `lit` looks is made black again.
fn asks_again(lit: u32) -> bool {
    lit < LOOKS_IN_A_ROW || lit.is_multiple_of(LOOKS_IN_A_ROW)
}

/// The helper process: displays that still repeat the first one repeat it no longer, and macOS
/// remembers that. The second one was the main one before, or 0. Then come pairs: a display, and
/// the one it repeated before or 0.
pub fn part_from_display(displays: &[u32]) -> Result<()> {
    let [stream, main, pairs @ ..] = displays else {
        anyhow::bail!("no display");
    };
    let (stream, main) = (*stream, *main);
    let online: Vec<_> = crate::cg::display_ids(true)?
        .into_iter()
        .map(|id| (id, CGDisplayMirrorsDisplay(id)))
        .collect();
    // Since the host asked, macOS may have undone it, or the user changed something.
    let parted = still_repeating(stream, pairs, &online);
    if parted.is_empty() {
        return helper::answer(Ok(()));
    }
    let mut places = Vec::new();
    if is_virtual(stream) && CGMainDisplayID() == stream {
        // Nobody sits in front of it. macOS moves displays that would overlap, or leave a gap, as
        // little as it can.
        places.extend(main_again(stream, main, &parted, &online).map(|id| (id, 0)));
        places.push((stream, FAR));
    }
    helper::answer(helper::configure(
        CGConfigureOption::Permanently,
        |transaction| {
            for &(id, before) in &parted {
                // SAFETY: The transaction is live, and 0 ends the repeating.
                let set = unsafe { CGConfigureDisplayMirrorOfDisplay(transaction, id, before) };
                if set != CGError::Success {
                    return set;
                }
            }
            for (id, x) in places {
                // SAFETY: The transaction is live, and these are display coordinates.
                let set = unsafe { CGConfigureDisplayOrigin(transaction, id, x, 0) };
                if set != CGError::Success {
                    return set;
                }
            }
            CGError::Success
        },
    ))
}

/// The pairs whose display still repeats the stream's, those on their own first: others repeat them.
/// `online` has each display and the one it repeats or 0. macOS refuses the whole change when one is
/// to repeat a display that has left or repeats another one itself, so that one is on its own too.
fn still_repeating(stream: u32, pairs: &[u32], online: &[(u32, u32)]) -> Vec<(u32, u32)> {
    if stream == 0 {
        return Vec::new();
    }
    let asked: Vec<_> = pairs
        .as_chunks()
        .0
        .iter()
        .map(|&[id, before]| (id, before))
        .filter(|&(id, _)| online.contains(&(id, stream)))
        .collect();
    let mut parted = asked.clone();
    for (_, before) in &mut parted {
        if !on_its_own(*before, &asked, online) {
            *before = 0;
        }
    }
    parted.sort_by_key(|&(_, before)| before != 0);
    parted
}

/// Whether a display repeats none once those in `parted` are as asked.
fn on_its_own(id: u32, parted: &[(u32, u32)], online: &[(u32, u32)]) -> bool {
    parted.contains(&(id, 0)) || online.contains(&(id, 0))
}

/// The main display once the others are parted from the stream's: the one that was it before, else
/// the first one.
fn main_again(
    stream: u32,
    before: u32,
    parted: &[(u32, u32)],
    online: &[(u32, u32)],
) -> Option<u32> {
    Some(before)
        .filter(|&id| id != stream && on_its_own(id, parted, online))
        .or_else(|| parted.iter().find(|(_, to)| *to == 0).map(|&(id, _)| id))
}

/// Parts the displays that still repeat the stream's although nobody holds them there, and brings
/// back what was before.
fn part(stream: u32, before: &Before) {
    let displays = left_repeating(stream, before);
    if displays.is_empty() {
        return;
    }
    let mut numbers = vec![stream, before.main];
    for id in displays {
        let to = before.repeating.iter().find(|(other, _)| *other == id);
        numbers.extend([id, to.map_or(0, |&(_, to)| to)]);
    }
    let until = Instant::now() + HELPER_BUDGET;
    match Helper::of_host("--part-from-display", &numbers, until) {
        Ok(_) => tracing::info!("the other displays no longer repeat the stream's"),
        Err(error) => tracing::warn!(
            error = format!("{error:#}"),
            "the other displays still repeat the stream's"
        ),
    }
}

/// The displays that repeat the stream's, without those that did before.
fn left_repeating(stream: u32, before: &Before) -> Vec<u32> {
    let mut displays = repeating(stream);
    displays.retain(|&id| !before.repeating.contains(&(id, stream)));
    displays
}

/// Whether a stream has its display as the only one now.
fn alone(target: &str) -> bool {
    crate::lock(&PRIMARY)
        .as_ref()
        .is_some_and(|active| active.only && active.target == target)
}

/// Parts displays that repeat a virtual one at its start, in a layout that keeps them on. `main`
/// was the main one before, or 0.
pub(super) fn part_from(output: &str, main: u32) -> Result<()> {
    let output = output.to_owned();
    display::on_owner(move || {
        let monitor = display::find_monitor(&output)?;
        if monitor.is_rubylight() && !alone(&monitor.device_id) {
            part(monitor.core_graphics_id(), &Before::now(main));
        }
        Ok(())
    })
}

/// When a changed main display is macOS's doing. Logging in brings back the arrangement of the
/// user's desktop, which leaves a stream on an empty screen. Later changes are the user's.
struct Logins {
    until: Instant,
}
impl Logins {
    fn settling(&mut self, locked: bool, now: Instant) -> bool {
        if locked {
            self.until = now + SETTLE;
        }
        now < self.until
    }
}

/// After a helper dies, a transient failure must not consume the only
/// notification. Stop retrying if the user picks a different main display.
#[derive(Default)]
struct Repair {
    previous: Option<u32>,
    attempts: u8,
}

impl Repair {
    fn needed(&mut self, lost: bool, main: u32) -> bool {
        if lost {
            self.previous = Some(main);
            self.attempts = REPLACEMENTS;
        }
        if self.previous != Some(main) || self.attempts == 0 {
            self.previous = None;
            return false;
        }
        self.attempts -= 1;
        true
    }
}

/// Other displays that come back on during the stream: a TV that is switched on, a monitor that is
/// plugged in, all of them after a sleep. They are put away again. One that keeps coming back, or
/// that the user wants on, stays on until it has been away for [`SETTLE`].
struct Away {
    asked: u8,
    seen: Instant,
}

/// What to do about them.
#[derive(Debug, PartialEq, Eq)]
enum Others {
    Leave,
    PutAway,
    /// The last time: they stay on beside the main display.
    LetStay,
}

impl Away {
    fn look(&mut self, showing: bool, now: Instant) -> Others {
        if !showing {
            return Others::Leave;
        }
        if now.duration_since(self.seen) >= SETTLE {
            self.asked = 0;
        }
        self.seen = now;
        match self.asked {
            0..=REPLACEMENTS => Others::PutAway,
            KEEPS_COMING => Others::LetStay,
            _ => Others::Leave,
        }
    }
}

/// Keeps the stream's display the main one through logins, and the only one all the time.
fn watch(target: String) -> mpsc::Sender<()> {
    let (hold, held) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("main-display".into())
        .spawn(move || {
            let mut logins = Logins {
                until: Instant::now() + SETTLE,
            };
            let mut wait = WATCH;
            let mut repair = Repair::default();
            while held.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Timeout) {
                let screen = crate::awake::state();
                // Nobody logs in on a sleeping screen, and nothing here may wake it.
                if screen.asleep {
                    continue;
                }
                let settling = logins.settling(screen.locked, Instant::now());
                let lost = repair.needed(lost_its_helper(&target), CGMainDisplayID());
                if !others_are_back(&target) && !lost && !settling {
                    continue;
                }
                let target = target.clone();
                match display::on_owner(move || take_back(&target)) {
                    Ok(taken) => {
                        repair = Repair::default();
                        wait = WATCH;
                        if taken {
                            tracing::info!("the stream's display is the main one again");
                        }
                    }
                    Err(error) => {
                        // Never given up: a Mac stays locked for hours, and what is in the way passes.
                        wait = (wait * 2).min(LONGEST_WATCH);
                        tracing::debug!(
                            error = format!("{error:#}"),
                            "the main display is not the stream's"
                        );
                    }
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "the main display is not kept through a login");
    }
    hold
}

/// Whether the helper ended although nobody asked it to, and another one may take over.
fn lost_its_helper(target: &str) -> bool {
    let mut state = crate::lock(&PRIMARY);
    let Some(active) = state.as_mut().filter(|active| active.target == target) else {
        return false;
    };
    active.note_ended() && active.ended <= REPLACEMENTS
}

/// Whether something is to be done about other displays beside a stream's that is to be the only
/// one.
fn others_are_back(target: &str) -> bool {
    let mut state = crate::lock(&PRIMARY);
    let Some(active) = state.as_mut().filter(|active| active.target == target) else {
        return false;
    };
    let showing = active.others_show(active.id);
    active.away.look(showing, Instant::now()) != Others::Leave
}

/// The displays that repeat `main`. None repeat 0, which is what macOS says of one on its own.
fn repeating(main: u32) -> Vec<u32> {
    if main == 0 {
        return Vec::new();
    }
    let mut others = others(true, main).unwrap_or_default();
    others.retain(|&id| CGDisplayMirrorsDisplay(id) == main);
    others
}

/// Whether macOS draws a desktop of its own on a display that is neither `main` nor a stream's.
fn others_on(main: u32) -> bool {
    others(false, main).is_ok_and(|others| !others.is_empty())
}

/// The displays that are neither `main` nor a stream's: with `online` the sleeping ones and those
/// that repeat another one too.
fn others(online: bool, main: u32) -> Result<Vec<u32>> {
    let mut displays = crate::cg::display_ids(online)?;
    displays.retain(|&id| id != main && !is_virtual(id));
    Ok(displays)
}

fn is_virtual(display: u32) -> bool {
    CGDisplayVendorNumber(display) == display::VIRTUAL_VENDOR
}

/// Whether the displays had to be changed. An error when they still are as they were.
fn take_back(target: &str) -> Result<bool> {
    match crate::lock(&PRIMARY).as_mut() {
        Some(active) if active.target == target => active.make_main(),
        // The stream may have ended since the watch last looked.
        _ => Ok(false),
    }
}

impl Active {
    fn note_ended(&mut self) -> bool {
        if !self.helper.as_mut().is_some_and(Helper::ended) {
            return false;
        }
        self.end_helper();
        self.ended = self.ended.saturating_add(1);
        tracing::warn!(
            times = self.ended,
            "the main display helper ended by itself"
        );
        true
    }

    /// macOS undoes what it did.
    fn end_helper(&mut self) {
        self.helper = None;
        self.dark.clear();
    }

    /// Whether another display shows something beside `id`, which is to be the only one: a desktop
    /// of its own, or the stream, when macOS brought it up repeating `id`.
    fn others_show(&mut self, id: u32) -> bool {
        if !self.only {
            return false;
        }
        // One that left is a new one when it comes back.
        if let Ok(online) = others(true, id) {
            self.dark.retain(|id| online.contains(id));
        }
        others_on(id) || repeating(id).iter().any(|id| !self.dark.contains(id))
    }

    fn make_main(&mut self) -> Result<bool> {
        let id = display::monitors()?
            .iter()
            .find(|monitor| monitor.device_id == self.target)
            .context("the stream's display is not on")?
            .core_graphics_id();
        self.id = id;
        let showing = self.others_show(id);
        let others = self.away.look(showing, Instant::now());
        if CGMainDisplayID() == id && others == Others::Leave {
            return Ok(false);
        }
        self.note_ended();
        ensure!(
            self.ended <= REPLACEMENTS,
            "its helper keeps ending by itself"
        );
        match others {
            Others::Leave => {}
            Others::PutAway => self.away.asked += 1,
            Others::LetStay => {
                self.away.asked += 1;
                tracing::warn!("another display keeps coming back on; it stays on");
            }
        }
        if self.only && (!showing || others == Others::PutAway) {
            match self.start(id, true) {
                Ok(()) => return Ok(true),
                Err(error) => tracing::warn!(
                    error = format!("{error:#}"),
                    "the other displays stay on for now"
                ),
            }
        }
        if self.only {
            // First: it can make another display the main one.
            self.end_helper();
            clean_up(id, &self.before);
        }
        self.start(id, false)?;
        Ok(true)
    }

    fn start(&mut self, id: u32, only: bool) -> Result<()> {
        let until = Instant::now() + HELPER_BUDGET;
        ask(
            until,
            ATTEMPT,
            || {
                self.end_helper();
                let mut displays = vec![id];
                if only {
                    displays.extend(others(true, id)?);
                }
                self.helper = Some(Helper::of_host("--hold-main-display", &displays, until)?);
                self.dark = displays.split_off(1);
                Ok(())
            },
            || CGMainDisplayID() == id && !(only && others_on(id)),
        )
    }
}

/// Starts a change and waits for it, and starts it again every `attempt` until `until`.
fn ask(
    until: Instant,
    attempt: Duration,
    mut start: impl FnMut() -> Result<()>,
    made: impl Fn() -> bool,
) -> Result<()> {
    loop {
        start()?;
        let again = (Instant::now() + attempt).min(until);
        while !made() {
            let now = Instant::now();
            // Another program holds the main display, or macOS is slow.
            ensure!(now < until, "macOS has not changed the displays yet");
            if now >= again {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if made() {
            return Ok(());
        }
        tracing::info!("macOS did not change the displays; asking again");
    }
}

// All changes run on the display owner, along with virtual display creation and removal.
static PRIMARY: Mutex<Option<Active>> = Mutex::new(None);
static HELD: AtomicBool = AtomicBool::new(false);

pub(super) fn held() -> bool {
    HELD.load(Ordering::Acquire)
}

/// A stream's hold on the main display.
pub(super) struct Primary {
    target: Option<String>,
    only: bool,
}

/// Starts to hold `target`, which the stream shows all the same when that fails.
fn hold(target: String, only: bool, main: u32) -> Active {
    let now = Instant::now();
    let mut active = Active {
        target: target.clone(),
        id: 0,
        only,
        before: Before::now(main),
        away: Away {
            asked: 0,
            seen: now,
        },
        helper: None,
        dark: Vec::new(),
        ended: 0,
        users: vec![only],
        _watch: watch(target),
    };
    // The watch tries again.
    if let Err(error) = active.make_main() {
        tracing::warn!(
            error = format!("{error:#}"),
            only,
            "the stream's display is not the main one"
        );
    }
    active
}

impl Primary {
    /// None while another stream's display is the main one. It stays so until that stream and this
    /// one have ended or paused. `main` was the main one before this one's display came up, or 0.
    pub fn acquire(output: &str, only: bool, main: u32) -> Result<Option<Self>> {
        let output = output.to_owned();
        display::on_owner(move || {
            let target = display::monitors()?
                .into_iter()
                .find(|m| m.matches(&output))
                .context("the stream's display is not on")?
                .device_id;
            let mut state = crate::lock(&PRIMARY);
            match state.as_mut() {
                Some(active) if active.target == target => active.users.push(only),
                Some(_) => return Ok(None),
                None => {
                    *state = Some(hold(target.clone(), only, main));
                    HELD.store(true, Ordering::Release);
                }
            }
            Ok(Some(Self {
                target: Some(target),
                only,
            }))
        })
    }

    /// Whether its display is the only one and not just the main one.
    pub fn only(&self) -> bool {
        self.target.as_deref().is_some_and(alone)
    }

    pub fn reapply(&self) -> Result<bool> {
        let Some(target) = self.target.clone() else {
            return Ok(false);
        };
        display::on_owner(move || {
            ensure!(
                display::monitors()?.iter().any(|m| m.device_id == target),
                "the stream's display is not on"
            );
            // As at the start: the stream goes on with another main display.
            Ok(take_back(&target).unwrap_or_else(|error| {
                tracing::warn!(
                    error = format!("{error:#}"),
                    "the stream's display is not the main one"
                );
                false
            }))
        })
    }

    pub fn end(mut self, remains: impl Send + 'static) {
        self.release(remains);
    }

    fn release(&mut self, remains: impl Send + 'static) {
        let Some(target) = self.target.take() else {
            return;
        };
        // Here and not on the owner, which may be busy or stuck: the other displays are back as
        // soon as the helper has ended, whatever else happens.
        let left = leave(&mut crate::lock(&PRIMARY), &target, self.only);
        display::post_on_owner(move || {
            match left {
                Left::Nobody(active) => {
                    // The stream may be back already.
                    if active.only && !alone(&target) {
                        clean_up(active.id, &active.before);
                    }
                }
                Left::NotOnly(id, before) => {
                    if !alone(&target) {
                        clean_up(id, &before);
                    }
                    if let Err(error) = take_back(&target) {
                        tracing::debug!(
                            error = format!("{error:#}"),
                            "the main display is not the stream's"
                        );
                    }
                }
                Left::Others => {}
            }
            // If this is the last lease of a virtual display, remove it after the change.
            drop(remains);
        });
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        self.release(());
    }
}

/// Who is left on a display that a stream leaves.
enum Left {
    /// Its helper has ended.
    Nobody(Active),
    /// Streams that want the other displays on. They are; now the display has to be the main one
    /// again. Its id, and what was before.
    NotOnly(u32, Before),
    Others,
}

/// Ends the helper that nobody needs any more. macOS brings the previous main display back, or
/// keeps the one the user chose meanwhile.
fn leave(state: &mut Option<Active>, target: &str, only: bool) -> Left {
    let Some(active) = state.as_mut().filter(|active| active.target == target) else {
        return Left::Others;
    };
    if let Some(at) = active.users.iter().position(|user| *user == only) {
        active.users.swap_remove(at);
    }
    if active.users.is_empty() {
        active.end_helper();
    } else if active.only && !active.users.contains(&true) {
        active.only = false;
        active.end_helper();
        return Left::NotOnly(active.id, active.before.clone());
    } else {
        return Left::Others;
    }
    HELD.store(false, Ordering::Release);
    state.take().map_or(Left::Others, Left::Nobody)
}

/// Parts what still repeats the stream's display after macOS had its time to undo it.
fn clean_up(id: u32, before: &Before) {
    let until = Instant::now() + UNDONE;
    while !left_repeating(id, before).is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    part(id, before);
}

fn relative_to(origin: Position, main: Position) -> Result<Position> {
    Ok(Position {
        x: origin
            .x
            .checked_sub(main.x)
            .context("display position overflow")?,
        y: origin
            .y
            .checked_sub(main.y)
            .context("display position overflow")?,
    })
}

/// Works on every display macOS has on: this runs in the helper, which owns no virtual display.
/// `others` repeat the main display.
fn make_main(main: u32, others: &[u32]) -> Result<()> {
    let displays = crate::cg::display_ids(false)?;
    let online = crate::cg::display_ids(true)?;
    ensure!(displays.contains(&main), "the display is not on");
    ensure!(
        CGDisplayMirrorsDisplay(main) == 0,
        "A mirrored display cannot be made the main display"
    );
    let position = |display| {
        let origin = CGDisplayBounds(display).origin;
        Position {
            x: origin.x as i32,
            y: origin.y as i32,
        }
    };
    let origin = position(main);
    let positions = displays
        .into_iter()
        .filter(|display| CGDisplayMirrorsDisplay(*display) == 0 && !others.contains(display))
        .map(|display| Ok((display, relative_to(position(display), origin)?)))
        .collect::<Result<Vec<_>>>()?;
    helper::configure(CGConfigureOption::ForAppOnly, |transaction| {
        for (display, Position { x, y }) in positions {
            // SAFETY: The transaction is live, and these are CoreGraphics display coordinates.
            let set = unsafe { CGConfigureDisplayOrigin(transaction, display, x, y) };
            if set != CGError::Success {
                return set;
            }
        }
        // One may have left since the host looked, and macOS would refuse all of it.
        for &other in others.iter().filter(|id| online.contains(id)) {
            // SAFETY: The transaction is live, and both are ids of connected displays.
            let set = unsafe { CGConfigureDisplayMirrorOfDisplay(transaction, other, main) };
            if set != CGError::Success {
                return set;
            }
        }
        CGError::Success
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_login_or_the_start_takes_the_main_display_back() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut logins = Logins {
            until: start + SETTLE,
        };
        assert!(logins.settling(false, after(9)));
        // The user made another display the main one.
        assert!(!logins.settling(false, after(11)));
        assert!(logins.settling(true, after(500)));
        assert!(logins.settling(false, after(509)));
        assert!(!logins.settling(false, after(510)));
    }

    #[test]
    fn other_displays_are_put_away_again_unless_one_keeps_coming_back() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut away = Away {
            asked: 0,
            seen: start,
        };
        // A TV that is switched on now and then.
        for turn in 1..=10 {
            assert_eq!(away.look(false, after(turn * 60)), Others::Leave);
            assert_eq!(away.look(true, after(turn * 60 + 1)), Others::PutAway);
            away.asked += 1;
        }
        // One that comes back every time stays on, however long that is.
        for second in 602..605 {
            assert_eq!(away.look(true, after(second)), Others::PutAway);
            away.asked += 1;
        }
        assert_eq!(away.look(true, after(605)), Others::LetStay);
        away.asked += 1;
        for second in 606..700 {
            assert_eq!(away.look(true, after(second)), Others::Leave);
        }
        // It was off for a while: a new start.
        assert_eq!(away.look(false, after(720)), Others::Leave);
        assert_eq!(away.look(true, after(721)), Others::PutAway);
    }

    fn active(users: &[bool]) -> Active {
        Active {
            target: "stream".into(),
            id: 7,
            only: users.contains(&true),
            before: Before::default(),
            away: Away {
                asked: 0,
                seen: Instant::now(),
            },
            helper: None,
            dark: Vec::new(),
            ended: 0,
            users: users.to_vec(),
            _watch: mpsc::channel().0,
        }
    }

    #[test]
    fn the_last_stream_to_leave_ends_the_helper_at_once() {
        let mut state = Some(active(&[true, true]));
        let held = helper::script("echo done; exec cat", SETTLE).unwrap();
        state.as_mut().unwrap().helper = Some(held);
        // Another stream's display is none of this one's business.
        assert!(matches!(leave(&mut state, "other", true), Left::Others));
        assert!(matches!(leave(&mut state, "stream", true), Left::Others));
        assert!(state.as_mut().is_some_and(|a| a.only && !a.note_ended()));
        let Left::Nobody(left) = leave(&mut state, "stream", true) else {
            panic!("somebody is left");
        };
        assert!(left.helper.is_none() && left.only && left.id == 7);
        assert!(state.is_none());
        assert!(matches!(leave(&mut state, "stream", true), Left::Others));
    }

    #[test]
    fn the_other_displays_stay_away_only_while_a_stream_wants_that() {
        // The one that wants them on leaves: nothing changes for the other.
        let mut state = Some(active(&[true, false]));
        assert!(matches!(leave(&mut state, "stream", false), Left::Others));
        assert!(state.as_ref().is_some_and(|a| a.only && a.users == [true]));

        // The one that wants them away leaves, whichever came first.
        for users in [[true, false], [false, true]] {
            let mut state = Some(active(&users));
            let held = state.as_mut().unwrap();
            held.before = Before {
                main: 2,
                repeating: vec![(3, 2)],
            };
            let before = held.before.clone();
            held.dark = vec![2, 3];
            held.helper = Some(helper::script("echo done; exec cat", SETTLE).unwrap());
            let Left::NotOnly(7, left) = leave(&mut state, "stream", true) else {
                panic!("the other displays stay away");
            };
            assert_eq!(left, before);
            let active = state.as_ref().unwrap();
            assert!(!active.only && active.helper.is_none() && active.dark.is_empty());
            assert_eq!(active.users, [false]);
        }
    }

    #[test]
    fn only_displays_that_still_repeat_the_stream_are_parted() {
        let pairs = [4, 2, 2, 0, 3, 0];
        let parted = |online: &[(u32, u32)]| still_repeating(7, &pairs, online);
        // Others repeat 2, so it comes first.
        assert_eq!(
            parted(&[(7, 0), (4, 7), (3, 7), (2, 7)]),
            [(2, 0), (3, 0), (4, 2)]
        );
        // macOS parted one meanwhile. One the host didn't ask about stays.
        assert_eq!(parted(&[(7, 0), (2, 0), (3, 7), (9, 7)]), [(3, 0)]);
        assert!(parted(&[(7, 0), (2, 0), (3, 0), (4, 2)]).is_empty());
        // No stream display was ever found: displays that repeat none don't count as repeating it.
        assert!(still_repeating(0, &pairs, &[(2, 0), (3, 0), (4, 2)]).is_empty());
        assert!(repeating(0).is_empty());
        assert!(left_repeating(0, &Before::default()).is_empty());
    }

    #[test]
    fn a_display_whose_partner_left_is_on_its_own_and_the_rest_is_parted_too() {
        let pairs = [4, 2, 2, 0, 3, 0];
        let parted = |online: &[(u32, u32)]| still_repeating(7, &pairs, online);
        assert_eq!(parted(&[(7, 0), (4, 7), (3, 7)]), [(4, 0), (3, 0)]);
        // Its partner repeats another display by now.
        assert_eq!(
            parted(&[(7, 0), (9, 0), (2, 9), (4, 7), (3, 7)]),
            [(4, 0), (3, 0)]
        );
        // Its partner was parted already.
        assert_eq!(parted(&[(7, 0), (2, 0), (4, 7)]), [(4, 2)]);
    }

    #[test]
    fn the_main_display_is_the_one_from_before_the_stream() {
        let online = [(7, 0), (1, 7), (2, 7), (3, 0)];
        let parted = [(1, 0), (2, 0)];
        assert_eq!(main_again(7, 2, &parted, &online), Some(2));
        // It came back on its own.
        assert_eq!(main_again(7, 3, &parted, &online), Some(3));
        // It left, or nobody knows it.
        for before in [0, 9, 7] {
            assert_eq!(main_again(7, before, &parted, &online), Some(1));
        }
        // It repeats another one now.
        assert_eq!(main_again(7, 2, &[(1, 0), (2, 1)], &online), Some(1));
        assert_eq!(main_again(7, 9, &[(2, 3)], &online), None);
    }

    #[test]
    fn a_display_that_stays_lit_is_asked_less_often() {
        let asked = |looks: std::ops::Range<u32>| looks.filter(|&lit| asks_again(lit)).count();
        assert_eq!(asked(0..50), 50);
        assert_eq!(asked(50..3050), 60);
    }

    #[test]
    fn a_helper_that_keeps_ending_is_given_up() {
        let mut active = active(&[false]);
        assert!(!active.note_ended());
        for times in 1..=REPLACEMENTS + 1 {
            active.helper = Some(helper::script("echo done", SETTLE).unwrap());
            let until = Instant::now() + SETTLE;
            while !active.note_ended() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(active.ended, times);
            assert!(!active.note_ended(), "each end counts once");
        }
        assert!(active.ended > REPLACEMENTS);
    }

    #[test]
    fn a_change_macos_dropped_is_asked_for_again_in_the_same_budget() {
        let asked = std::cell::Cell::new(0);
        let start = || {
            asked.set(asked.get() + 1);
            Ok(())
        };
        let soon = Duration::from_millis(20);
        ask(Instant::now() + SETTLE, soon, start, || asked.get() == 2).unwrap();
        assert_eq!(asked.get(), 2);

        // One that works is asked for once.
        asked.set(0);
        ask(Instant::now() + SETTLE, soon, start, || true).unwrap();
        assert_eq!(asked.get(), 1);

        let began = Instant::now();
        assert!(ask(began + soon * 3, soon, start, || false).is_err());
        assert!(began.elapsed() < SETTLE);
    }

    #[test]
    fn lost_helper_retries_until_success_change_or_exhaustion() {
        let mut repair = Repair::default();
        assert!(repair.needed(true, 1));
        // Enumeration failed after the only notification.
        assert!(repair.needed(false, 1));
        repair = Repair::default();
        assert!(!repair.needed(false, 1));
        assert!(repair.needed(true, 1));
        assert!(!repair.needed(false, 2));
        assert!(!repair.needed(false, 1));
        for turn in 0..REPLACEMENTS {
            assert!(repair.needed(turn == 0, 1));
        }
        assert!(!repair.needed(false, 1));
    }

    #[test]
    fn making_a_display_main_rebases_origins_without_reordering() {
        let positions = [
            Position { x: -1280, y: 120 },
            Position { x: 0, y: 0 },
            Position { x: 2560, y: -180 },
        ];
        let shifted = positions.map(|position| relative_to(position, positions[2]).unwrap());
        assert_eq!(
            shifted,
            [
                Position { x: -3840, y: 300 },
                Position { x: -2560, y: 180 },
                Position { x: 0, y: 0 }
            ]
        );
        assert_eq!(
            shifted.map(|position| relative_to(position, shifted[1]).unwrap()),
            positions
        );
    }

    /// The Mac's own screen is the other display. It ends within seconds, and a killed test too
    /// gives the screen back.
    #[test]
    #[ignore = "changes the Mac's live displays; needs a built host in RUBYLIGHT_TEST_HOST"]
    #[allow(clippy::print_stdout)]
    fn live_only_display_and_everything_back() -> Result<()> {
        use crate::{
            display::{Guard, Snapshot, VirtualOptions, find_monitor, shutdown_virtual_displays},
            display_arrangement::Lease,
        };
        use butterpollo_media_policy::display_policy::Arrangement;
        use butterpollo_media_policy::framegen::Rate;
        let awake = crate::awake::Hold::new()?;
        let wait = |ready: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !ready() && began.elapsed() < SETTLE {
                std::thread::sleep(Duration::from_millis(20));
            }
            println!("  {} ms", began.elapsed().as_millis());
            ready()
        };
        let layout = || Snapshot::capture().map(|s| (serde_json::json!(s.nodes), s.modes));
        ensure!(wait(&|| CGMainDisplayID() != 0), "no screen is awake");
        let before = layout()?;
        let make = |name, (width, height, rate), dense| -> Result<_> {
            let options = VirtualOptions {
                dense,
                ..VirtualOptions::default()
            };
            let guard = Guard::new_virtual_options(
                "",
                true,
                name,
                width,
                height,
                Rate(rate),
                None,
                None,
                None,
                &options,
            )?;
            let id = find_monitor(&guard.output)?.core_graphics_id();
            Ok((guard, id))
        };
        let checked = (|| {
            let (stream, id) = make("rubylight-live-only", (2560, 1664, 120_000), true)?;
            let shown = || (display::current_timing(id), crate::cg::current_density(id));
            let mode = shown();
            let beside = others(false, id)?;
            ensure!(!beside.is_empty(), "there is no other display");
            let alone = || {
                CGMainDisplayID() == id
                    && !others_on(id)
                    && beside.iter().all(|&id| crate::cg::dark_mirror(id))
            };
            let state = || {
                let dark =
                    |&id: &u32| (id, CGDisplayMirrorsDisplay(id), crate::cg::dark_mirror(id));
                let beside: Vec<_> = beside.iter().map(dark).collect();
                let on = others(false, id);
                format!("main {} of {id}, {beside:?}, on {on:?}", CGMainDisplayID())
            };
            let asked = Arrangement::Exclusive;
            let lease = |output: &str| Lease::acquire(output, asked, &[], true, None, "");
            let first = lease(&stream.output)?;
            ensure!(
                alone() && first.arrangement() == asked,
                "not alone: {}",
                state()
            );
            ensure!(shown() == mode, "{mode:?} became {:?}", shown());
            // macOS lights them all when it gives one a colour profile.
            objc2_core_graphics::CGDisplayRestoreColorSyncSettings();
            ensure!(wait(&alone), "a colour profile undid it: {}", state());
            // A second stream with a display of its own leaves the first one's alone.
            let (other, next) = make("rubylight-live-next", (1920, 1080, 60_000), false)?;
            let second = lease(&other.output)?;
            let extended = || second.arrangement() == Arrangement::Extended;
            ensure!(extended(), "two displays are the main one");
            ensure!(wait(&alone), "a second display undid it: {}", state());
            stream.reshape_virtual(1920, 1200)?;
            ensure!(wait(&alone), "a new size undid it: {}", state());
            // Nobody watches the first one: nothing stays black, and the second doesn't get them.
            let all_back = || {
                let back = |&id: &u32| CGDisplayMirrorsDisplay(id) == 0 && !crate::cg::dark(id);
                beside.iter().all(back)
            };
            ensure!(first.pause() && !first.pause(), "it was not away");
            ensure!(wait(&all_back), "not back in the pause: {}", state());
            std::thread::sleep(WATCH * 4);
            ensure!(all_back() && extended(), "away again: {}", state());
            first.resume(&stream.output)?;
            ensure!(wait(&alone), "not alone after the pause: {}", state());
            first.end(stream);
            ensure!(wait(&all_back), "not back at the end: {}", state());
            std::thread::sleep(WATCH * 4);
            ensure!(all_back() && extended(), "away again: {}", state());
            // Its own return makes it the only one.
            second.resume(&other.output)?;
            ensure!(CGMainDisplayID() == next && !others_on(next), "{}", state());
            second.end(other);
            Ok(())
        })();
        let removed = shutdown_virtual_displays();
        let back = wait(&|| layout().is_ok_and(|now| now == before));
        drop(awake);
        checked?;
        ensure!(removed && back && !held(), "not as before: {:?}", layout()?);
        Ok(())
    }
}
