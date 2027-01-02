//! Whether an approved Store app starts in Work now, and the words for the device if it doesn't.
//!
//! Three things can stand in the way of an app that Windows would start. Windows can install
//! another version while Work is open. The app can be open at the PC already: both copies use the
//! same data, and some apps end their second copy at once. And some entries of the Start menu
//! only start another program and end, which Work can never show.
//!
//! None of this keeps anything out of Work: the worker proves every program by itself. The host
//! asks for the reason here, and it only holds back a start that would not work or that somebody
//! should think about first. Everything is decided from what the host saw; nothing asks Windows.

use super::StoreProgram;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// A second request after a question means yes. One that comes faster than anybody reads is the
/// same tap, and a much later one gets the question again.
const READ: Duration = Duration::from_secs(1);
const ANSWER: Duration = Duration::from_secs(60);
/// A copy that ends within this time and never had a window started another program, or left the
/// work to the copy that was open already.
const SHORT: Duration = Duration::from_secs(10);

/// Why an approved Store app does not start now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Windows installed another version since this session began.
    Updated,
    /// It is not installed any more, or not in a form that opens in Work.
    Missing,
    /// A question: it is open at the PC.
    OpenAtPc,
    /// The same question after its last copy here ended at once.
    EndedOpenAtPc,
    /// It ended without a window although no other copy was open.
    OnlyStartsAnother,
}

impl Hold {
    /// The device shows these words as they are.
    pub fn message(self) -> &'static str {
        match self {
            Self::Updated => {
                "This app was updated on the PC. End the second desktop once, then it opens in the new version."
            }
            Self::Missing => {
                "This app is no longer installed on the PC, or an update changed it so that the second desktop can't open it."
            }
            Self::OpenAtPc => {
                "This app is also open at the PC, and both copies use the same data. Open it again to start it here anyway."
            }
            Self::EndedOpenAtPc => {
                "This app closed again at once. It is also open at the PC, and some apps allow only one copy. Close it there, then open it here."
            }
            Self::OnlyStartsAnother => {
                "This app closed again without showing a window. It probably only starts another program, which the second desktop can't show. End the second desktop to try it again."
            }
        }
    }

    /// The word for the log.
    pub fn code(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Missing => "missing",
            Self::OpenAtPc => "open_at_pc",
            Self::EndedOpenAtPc => "ended_open_at_pc",
            Self::OnlyStartsAnother => "only_starts_another",
        }
    }
}

/// What Windows has installed, compared with what this session opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    Same,
    Updated,
    Missing,
}

/// One running copy in Work, as the list of its windows names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunningCopy {
    pub app: u64,
    pub pid: u32,
    pub created: u64,
    pub has_window: bool,
}

/// The host's own hold on a running copy.
pub trait Watch {
    /// How long it ran, once it has ended.
    fn lasted(&self) -> Option<Duration>;
}

struct Run<W> {
    started: Instant,
    /// The copy, from the first look that found it.
    copy: Option<(u32, u64, Option<W>)>,
    /// Another copy was open at the PC when it started, as far as anybody knows.
    beside: bool,
    had_window: bool,
}

impl<W: Watch> Run<W> {
    fn is(&self, copy: &RunningCopy) -> bool {
        matches!(self.copy, Some((pid, created, _)) if (pid, created) == (copy.pid, copy.created))
    }

    /// Whether it ended soon and without a window. What nobody can know counts as no.
    fn ended_at_once(&self, now: Instant) -> bool {
        let lasted = match &self.copy {
            Some((_, _, watch)) => watch.as_ref().and_then(Watch::lasted),
            // It was gone before the first look.
            None => Some(now.saturating_duration_since(self.started)),
        };
        !self.had_window && lasted.is_some_and(|lasted| lasted < SHORT)
    }
}

/// How the last copy ended without a window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Alone,
    BesideAnother,
}

/// A second request can only answer the question shown for this exact installation and device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    at: Instant,
    device: String,
    package: StoreProgram,
}

struct App<W> {
    asked: Option<Question>,
    /// Whether it was open at the PC when it was last allowed to start.
    beside: bool,
    run: Option<Run<W>>,
    ended: Option<Ended>,
    held: Option<Hold>,
}

/// The Store apps of one Work session.
pub struct Starts<W>(BTreeMap<u64, App<W>>);

impl<W> Default for Starts<W> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<W: Watch> Starts<W> {
    pub fn new(apps: impl IntoIterator<Item = u64>) -> Self {
        let app = || App {
            asked: None,
            // An app that Work opens by itself was not asked about.
            beside: true,
            run: None,
            ended: None,
            held: None,
        };
        Self(apps.into_iter().map(|id| (id, app())).collect())
    }

    /// A request to start `id`. Any other program than this session's Store apps may.
    pub fn ask(
        &mut self,
        id: u64,
        now: Instant,
        installed: Installed,
        open_at_pc: bool,
        device: &str,
        package: &StoreProgram,
    ) -> Result<(), Hold> {
        let Some(app) = self.0.get_mut(&id) else {
            return Ok(());
        };
        app.held = match installed {
            Installed::Updated => Some(Hold::Updated),
            Installed::Missing => Some(Hold::Missing),
            Installed::Same if app.ended == Some(Ended::Alone) => Some(Hold::OnlyStartsAnother),
            Installed::Same if open_at_pc => {
                let answered = app.asked.as_ref().is_some_and(|asked| {
                    !device.is_empty()
                        && asked.device == device
                        && &asked.package == package
                        && (READ..=ANSWER).contains(&now.saturating_duration_since(asked.at))
                });
                let question = match app.ended {
                    Some(_) => Hold::EndedOpenAtPc,
                    None => Hold::OpenAtPc,
                };
                (!answered).then_some(question)
            }
            Installed::Same => None,
        };
        match app.held {
            Some(hold) => {
                app.asked = hold.is_question().then(|| Question {
                    at: now,
                    device: device.to_owned(),
                    package: package.clone(),
                });
                Err(hold)
            }
            None => {
                app.asked = None;
                app.beside = open_at_pc;
                Ok(())
            }
        }
    }

    /// The question that stands for `id`. A failed start ends the session, the question stays.
    pub fn asked(&self, id: u64) -> Option<Question> {
        self.0.get(&id)?.asked.clone()
    }

    /// A question that an earlier session asked about `id`.
    pub fn remember(&mut self, id: u64, asked: Question) {
        if let Some(app) = self.0.get_mut(&id) {
            app.asked = Some(asked);
        }
    }

    /// Nobody was shown the question about `id`: the next request asks it again.
    pub fn unasked(&mut self, id: u64) {
        if let Some(app) = self.0.get_mut(&id) {
            (app.asked, app.held) = (None, None);
        }
    }

    /// Whether `id` was last let start beside a copy that is open at the PC.
    pub fn beside(&self, id: u64) -> bool {
        self.0.get(&id).is_some_and(|app| app.beside)
    }

    /// Windows runs `id` since now.
    pub fn started(&mut self, id: u64, now: Instant) {
        if let Some(app) = self.0.get_mut(&id) {
            app.run = Some(Run {
                started: now,
                copy: None,
                beside: app.beside,
                had_window: false,
            });
        }
    }

    /// The copies that run now. A copy is watched from the first look that finds it.
    pub fn looked(
        &mut self,
        now: Instant,
        running: &[RunningCopy],
        watch: impl Fn(&RunningCopy) -> Option<W>,
    ) {
        for (id, app) in &mut self.0 {
            let copy = running.iter().find(|copy| copy.app == *id);
            // Not the copy of the last look: that one has ended.
            if let Some(run) = &app.run
                && copy.is_none_or(|copy| run.copy.is_some() && !run.is(copy))
            {
                if run.ended_at_once(now) {
                    app.ended = Some(if run.beside {
                        Ended::BesideAnother
                    } else {
                        Ended::Alone
                    });
                }
                app.run = None;
            }
            let Some(copy) = copy else { continue };
            let run = app.run.get_or_insert(Run {
                started: now,
                copy: None,
                beside: app.beside,
                had_window: false,
            });
            if run.copy.is_none() {
                run.copy = Some((copy.pid, copy.created, watch(copy)));
            }
            if copy.has_window {
                run.had_window = true;
                app.ended = None;
            }
        }
    }

    /// The words for a request that [`Self::ask`] just held back, once.
    pub fn take_held(&mut self, id: u64) -> Option<Hold> {
        self.0.get_mut(&id)?.held.take()
    }
}

impl Hold {
    fn is_question(self) -> bool {
        matches!(self, Self::OpenAtPc | Self::EndedOpenAtPc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    const PAINT: u64 = 7;
    fn package() -> StoreProgram {
        StoreProgram::parse(
            r"C:\Program Files\WindowsApps\Contoso.Paint_1.0.0.0_x64__8wekyb3d8bbwe\Paint.exe",
        )
        .unwrap()
    }
    const START: RunningCopy = RunningCopy {
        app: PAINT,
        pid: 100,
        created: 1,
        has_window: false,
    };

    /// How long the copy ran, once the test ends it.
    #[derive(Clone, Default)]
    struct Ends(Rc<Cell<Option<Duration>>>);
    impl Watch for Ends {
        fn lasted(&self) -> Option<Duration> {
            self.0.get()
        }
    }

    struct Session {
        starts: Starts<Ends>,
        ends: Ends,
        now: Instant,
    }

    impl Session {
        fn new() -> Self {
            Self {
                starts: Starts::new([PAINT]),
                ends: Ends::default(),
                now: Instant::now(),
            }
        }
        fn wait(&mut self, seconds: u64) {
            self.now += Duration::from_secs(seconds);
        }
        fn ask(&mut self, open_at_pc: bool) -> Result<(), Hold> {
            self.starts.ask(
                PAINT,
                self.now,
                Installed::Same,
                open_at_pc,
                "tablet",
                &package(),
            )
        }
        fn look(&mut self, running: &[RunningCopy]) {
            let ends = self.ends.clone();
            self.starts
                .looked(self.now, running, |_| Some(ends.clone()));
        }
        /// Start it, look at it and let it end after `lasted`, with or without a window.
        fn run(&mut self, open_at_pc: bool, has_window: bool, lasted: u64) {
            // At most one question stands before the start. A rule that holds for ever fails here.
            if self.ask(open_at_pc).is_err() {
                self.wait(5);
                assert_eq!(self.ask(open_at_pc), Ok(()));
            }
            self.starts.started(PAINT, self.now);
            self.ends = Ends::default();
            self.look(&[RunningCopy {
                has_window,
                ..START
            }]);
            self.wait(lasted);
            self.ends.0.set(Some(Duration::from_secs(lasted)));
            self.look(&[]);
        }
    }

    #[test]
    fn an_app_open_at_the_pc_starts_only_after_a_second_request() {
        let mut work = Session::new();
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        assert_eq!(work.starts.take_held(PAINT), Some(Hold::OpenAtPc));
        assert_eq!(work.starts.take_held(PAINT), None);
        // The same tap, twice.
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        work.wait(5);
        assert_eq!(work.ask(true), Ok(()));
        assert_eq!(work.starts.take_held(PAINT), None);
        // The next start is a new question, and so is an answer that comes much later.
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        work.wait(61);
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        // Closed at the PC meanwhile: nothing to ask.
        assert_eq!(work.ask(false), Ok(()));
        work.wait(5);
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
    }

    #[test]
    fn a_question_is_answered_in_the_next_session_too() {
        let mut work = Session::new();
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        let asked = work.starts.asked(PAINT).unwrap();
        work.starts = Starts::new([PAINT]);
        work.wait(15);
        work.starts.remember(PAINT, asked);
        assert_eq!(work.ask(true), Ok(()));
        assert!(work.starts.beside(PAINT) && !work.starts.beside(99));
    }

    #[test]
    fn only_the_same_device_and_pinned_version_can_answer_after_work_restarts() {
        let mut updated = package();
        updated.full_name = updated.full_name.replace("1.0.0.0", "2.0.0.0");
        for (device, installed) in [("phone", package()), ("tablet", updated), ("", package())] {
            let mut work = Session::new();
            assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
            let question = work.starts.asked(PAINT).unwrap();
            work.starts = Starts::new([PAINT]);
            work.starts.remember(PAINT, question);
            work.wait(2);
            assert_eq!(
                work.starts
                    .ask(PAINT, work.now, Installed::Same, true, device, &installed),
                Err(Hold::OpenAtPc)
            );
            work.wait(2);
            assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        }
    }

    #[test]
    fn a_question_that_nobody_read_is_asked_again() {
        let mut work = Session::new();
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
        work.starts.unasked(PAINT);
        assert_eq!(work.starts.take_held(PAINT), None);
        work.wait(5);
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
    }

    #[test]
    fn another_version_or_none_holds_every_start_back() {
        let mut work = Session::new();
        for (installed, hold) in [
            (Installed::Updated, Hold::Updated),
            (Installed::Missing, Hold::Missing),
        ] {
            for open_at_pc in [false, true, true] {
                work.wait(5);
                assert_eq!(
                    work.starts
                        .ask(PAINT, work.now, installed, open_at_pc, "tablet", &package()),
                    Err(hold)
                );
            }
        }
        // That was no question, so this one is the first.
        work.wait(5);
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
    }

    #[test]
    fn a_program_that_only_starts_another_is_not_started_again_in_this_session() {
        let mut work = Session::new();
        work.run(false, false, 2);
        for open_at_pc in [false, true, true] {
            work.wait(5);
            assert_eq!(work.ask(open_at_pc), Err(Hold::OnlyStartsAnother));
        }
        let mut next = Session::new();
        assert_eq!(next.ask(false), Ok(()));
    }

    #[test]
    fn a_copy_that_ends_beside_the_one_at_the_pc_never_blocks_the_app() {
        let mut work = Session::new();
        work.run(true, false, 2);
        work.wait(5);
        assert_eq!(work.ask(true), Err(Hold::EndedOpenAtPc));
        work.wait(5);
        assert_eq!(work.ask(true), Ok(()));
        // Closed there, as the words say.
        assert_eq!(work.ask(false), Ok(()));
        // One that Work opened by itself was not asked about, so it blocks nothing either.
        let mut first = Session::new();
        first.look(&[START]);
        first.ends.0.set(Some(Duration::from_secs(1)));
        first.look(&[]);
        assert_eq!(first.ask(true), Err(Hold::EndedOpenAtPc));
        assert_eq!(first.ask(false), Ok(()));
    }

    #[test]
    fn only_a_short_run_without_a_window_counts() {
        for (has_window, lasted) in [(true, 2), (false, 10), (false, 3600), (true, 3600)] {
            let mut work = Session::new();
            work.run(false, has_window, lasted);
            assert_eq!(work.ask(false), Ok(()), "{has_window} {lasted}");
        }
        // A window after all: what the run before said is out of date.
        let mut work = Session::new();
        work.run(true, false, 2);
        work.run(true, true, 30);
        work.wait(5);
        assert_eq!(work.ask(true), Err(Hold::OpenAtPc));
    }

    #[test]
    fn what_nobody_could_see_blocks_nothing() {
        // Gone before the first look, which the host takes right after the start.
        let mut work = Session::new();
        assert_eq!(work.ask(false), Ok(()));
        work.starts.started(PAINT, work.now);
        work.wait(1);
        work.look(&[]);
        assert_eq!(work.ask(false), Err(Hold::OnlyStartsAnother));
        // The first look comes too late to say anything.
        let mut work = Session::new();
        work.starts.started(PAINT, work.now);
        work.wait(60);
        work.look(&[]);
        assert_eq!(work.ask(false), Ok(()));
        // Windows gave the host no hold on the copy.
        let mut work = Session::new();
        assert_eq!(work.ask(false), Ok(()));
        work.starts.started(PAINT, work.now);
        work.starts.looked(work.now, &[START], |_| None);
        work.wait(2);
        work.look(&[]);
        assert_eq!(work.ask(false), Ok(()));
    }

    #[test]
    fn a_new_copy_is_never_taken_for_the_one_before() {
        let mut work = Session::new();
        assert_eq!(work.ask(false), Ok(()));
        work.starts.started(PAINT, work.now);
        work.look(&[START]);
        let first = std::mem::take(&mut work.ends);
        first.0.set(Some(Duration::from_secs(2)));
        work.wait(2);
        // Restarted between two looks, perhaps even with the same number.
        work.look(&[RunningCopy {
            created: 2,
            ..START
        }]);
        assert_eq!(work.ask(false), Err(Hold::OnlyStartsAnother));
        // Its window shows that the app is fine.
        work.look(&[RunningCopy {
            created: 2,
            has_window: true,
            ..START
        }]);
        assert_eq!(work.ask(false), Ok(()));
    }

    #[test]
    fn programs_that_are_no_store_apps_are_not_held_back() {
        let mut work = Session::new();
        for installed in [Installed::Same, Installed::Updated, Installed::Missing] {
            assert_eq!(
                work.starts
                    .ask(8, work.now, installed, true, "tablet", &package()),
                Ok(())
            );
        }
        work.starts.started(8, work.now);
        work.look(&[RunningCopy { app: 8, ..START }]);
        work.look(&[]);
        assert_eq!(work.starts.take_held(8), None);
    }

    #[test]
    fn every_reason_has_its_own_words() {
        let all = [
            Hold::Updated,
            Hold::Missing,
            Hold::OpenAtPc,
            Hold::EndedOpenAtPc,
            Hold::OnlyStartsAnother,
        ];
        for (index, hold) in all.iter().enumerate() {
            assert!(hold.message().ends_with('.'));
            for other in &all[..index] {
                assert_ne!(hold.message(), other.message());
                assert_ne!(hold.code(), other.code());
            }
        }
    }
}
