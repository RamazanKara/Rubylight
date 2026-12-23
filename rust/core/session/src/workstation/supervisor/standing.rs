//! The console's confirmation of a worker, which stands for a moment.
//!
//! The full check asks Windows for all sessions and both sign-ins, has the console confirm
//! them over its own channel, and asks Windows again: some 20 ms. Fetching one picture
//! checks its window many times over, so the full check can't be part of each. It stands for
//! [`STANDS`] from its beginning. A thread of the worker takes the next one every
//! [`RENEWED`], beside the pictures, for as long as there is question after question.
//! Whoever finds it too old takes it themselves.
//!
//! In between, everybody who asks still checks the worker's own process, its sign-in and its
//! desktop, and that the console has not closed the channel. The console closes it on any
//! reported change of either session, and looks at both sign-ins itself every 50 ms. One
//! failure of any of these ends it for everybody and for good.

use super::{Result, bridge::Port, confirmation::Identity, handshake::Link};
use std::{
    sync::{Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};

/// How long a full check counts, from its beginning.
pub const STANDS: Duration = Duration::from_millis(100);
/// How often the thread beside the pictures takes the next one.
pub const RENEWED: Duration = Duration::from_millis(50);

/// Why a check failed.
#[derive(Debug, PartialEq, Eq)]
pub enum Broken<E> {
    /// What the worker sees for itself is in disorder.
    Check(E),
    /// The console did not confirm it, now or before.
    Lost,
}

#[derive(Default)]
struct Seen {
    verified: Option<Instant>,
    /// Somebody asked since the last [`Standing::wanted`], and before it as well.
    asked: bool,
    asked_before: bool,
    lost: bool,
}

pub struct Standing<P> {
    /// Held only for one exchange with the console, never while the worker looks at Windows.
    link: Mutex<Option<Link<P>>>,
    seen: Mutex<Seen>,
}

impl<P: Port> Standing<P> {
    pub fn new(link: Link<P>) -> Self {
        Self {
            link: Mutex::new(Some(link)),
            seen: Mutex::default(),
        }
    }

    /// `local` is the check for every time, `sample` the worker's part of the full one.
    pub fn recheck<E>(
        &self,
        local: impl FnOnce() -> std::result::Result<(), E>,
        sample: impl FnMut() -> std::result::Result<Identity, E>,
    ) -> std::result::Result<(), Broken<E>> {
        self.recheck_at(&Instant::now, local, sample)
    }

    /// Take the full check now, whoever it is for.
    pub fn renew<E>(
        &self,
        sample: impl FnMut() -> std::result::Result<Identity, E>,
    ) -> std::result::Result<(), Broken<E>> {
        self.renew_at(&Instant::now, sample)
    }

    /// Asked every [`RENEWED`]: whether there were questions in this time and in the one
    /// before, as with pictures. For a single look every now and then Windows is not asked
    /// twice. An error once it is lost.
    pub fn wanted(&self) -> std::result::Result<bool, Broken<()>> {
        let mut seen = self.seen()?;
        let now = std::mem::take(&mut seen.asked);
        Ok(std::mem::replace(&mut seen.asked_before, now) && now)
    }

    fn recheck_at<E>(
        &self,
        now: &impl Fn() -> Instant,
        local: impl FnOnce() -> std::result::Result<(), E>,
        sample: impl FnMut() -> std::result::Result<Identity, E>,
    ) -> std::result::Result<(), Broken<E>> {
        self.seen()?.asked = true;
        if self.stands(now())? {
            self.or_lose(local().map_err(Broken::Check))?;
            self.or_lose(self.still_open())?;
            // It may have grown too old or been lost since.
            if self.stands(now())? {
                return Ok(());
            }
        }
        self.renew_at(now, sample)
    }

    fn renew_at<E>(
        &self,
        now: &impl Fn() -> Instant,
        mut sample: impl FnMut() -> std::result::Result<Identity, E>,
    ) -> std::result::Result<(), Broken<E>> {
        drop(self.seen()?);
        let began = now();
        self.or_lose((|| {
            let local = sample().map_err(Broken::Check)?;
            self.confirm(local).map_err(|_| Broken::Lost)?;
            sample().map_err(Broken::Check)?;
            let mut seen = self.seen()?;
            seen.verified = seen.verified.max(Some(began));
            Ok(())
        })())
    }

    fn confirm(&self, local: Identity) -> Result<()> {
        let mut link = self
            .link
            .lock()
            .map_err(|_| super::ProviderError::Unavailable)?;
        link.as_mut()
            .ok_or(super::ProviderError::Unavailable)?
            .confirm(local)
    }

    fn still_open<E>(&self) -> std::result::Result<(), Broken<E>> {
        match self.link.try_lock() {
            Ok(mut link) => link
                .as_mut()
                .and_then(|link| link.check_open().ok())
                .ok_or(Broken::Lost),
            // The console is being asked at this moment. If it has closed the channel, that
            // question fails, and it is lost for everybody.
            Err(TryLockError::WouldBlock) => Ok(()),
            Err(TryLockError::Poisoned(_)) => Err(Broken::Lost),
        }
    }

    fn stands<E>(&self, now: Instant) -> std::result::Result<bool, Broken<E>> {
        Ok(self.seen()?.verified.is_some_and(|at| {
            now.checked_duration_since(at)
                .is_some_and(|age| age < STANDS)
        }))
    }

    fn seen<E>(&self) -> std::result::Result<MutexGuard<'_, Seen>, Broken<E>> {
        self.seen
            .lock()
            .ok()
            .filter(|seen| !seen.lost)
            .ok_or(Broken::Lost)
    }

    fn or_lose<T, E>(
        &self,
        result: std::result::Result<T, Broken<E>>,
    ) -> std::result::Result<T, Broken<E>> {
        if result.is_err() {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).lost = true;
            // Tells the console. A question under way sees the loss when it returns.
            if let Ok(mut link) = self.link.try_lock() {
                *link = None;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ProviderError, WorkerStamp, confirmation::Server};
    use super::*;
    use crate::workstation::child::ChildSessions;
    use std::{cell::Cell, collections::VecDeque, rc::Rc, result::Result as Std};

    fn identity() -> Identity {
        Identity::new(
            ChildSessions {
                parent: 1,
                child: 2,
            },
            WorkerStamp {
                pid: 3,
                created: 300,
                logon: 4,
            },
            100,
            200,
        )
        .unwrap()
    }

    type During = Rc<Cell<Option<Box<dyn FnOnce()>>>>;

    #[derive(Default)]
    struct Console {
        server: Server,
        replies: VecDeque<Vec<u8>>,
        closed: Rc<Cell<bool>>,
        during: During,
    }

    impl Port for Console {
        fn try_send(&mut self, data: &[u8]) -> Result<bool> {
            if let Some(happens) = self.during.take() {
                happens();
            }
            let reply = self.server.answer(data, || Ok(identity()))?;
            self.replies.push_back(reply.to_vec());
            Ok(true)
        }
        fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
            if self.closed.get() {
                return Err(ProviderError::Unavailable);
            }
            Ok(self.replies.pop_front())
        }
    }

    /// A worker with made-up time that counts what it asks Windows.
    struct Worker {
        standing: Rc<Standing<Console>>,
        start: Instant,
        ms: Rc<Cell<u64>>,
        locals: Cell<u32>,
        samples: Cell<u32>,
        closed: Rc<Cell<bool>>,
        during: During,
    }

    impl Worker {
        fn new() -> Self {
            let console = Console::default();
            let (closed, during) = (console.closed.clone(), console.during.clone());
            Self {
                standing: Rc::new(Standing::new(Link::new(console))),
                start: Instant::now(),
                ms: Rc::default(),
                locals: Cell::new(0),
                samples: Cell::new(0),
                closed,
                during,
            }
        }
        fn now(&self) -> Instant {
            self.start + Duration::from_millis(self.ms.get())
        }
        fn sample(&self) -> Std<Identity, &'static str> {
            self.samples.set(self.samples.get() + 1);
            Ok(identity())
        }
        fn ask(&self) -> Std<(), Broken<&'static str>> {
            self.ask_while(|| Ok(()))
        }
        fn ask_while(
            &self,
            local: impl FnOnce() -> Std<(), &'static str>,
        ) -> Std<(), Broken<&'static str>> {
            self.standing.recheck_at(
                &|| self.now(),
                || {
                    self.locals.set(self.locals.get() + 1);
                    local()
                },
                || self.sample(),
            )
        }
        fn renew(&self) -> Std<(), Broken<&'static str>> {
            self.standing.renew_at(&|| self.now(), || self.sample())
        }
    }

    #[test]
    fn pictures_never_take_the_full_check_while_it_is_renewed_beside_them() {
        let worker = Worker::new();
        worker.ask().unwrap();
        assert_eq!(worker.samples.replace(0), 2);
        for ms in 1..=1000 {
            worker.ms.set(ms);
            if ms % 50 == 0 {
                worker.renew().unwrap();
                assert_eq!(worker.samples.replace(0), 2);
            }
            // Sixty pictures a second with nine checks of their window.
            if ms % 16 == 0 {
                worker.locals.set(0);
                (0..9).for_each(|_| worker.ask().unwrap());
                assert_eq!((worker.locals.get(), worker.samples.get()), (9, 0));
            }
        }
    }

    #[test]
    fn it_stands_for_a_tenth_of_a_second_from_its_beginning() {
        let worker = Worker::new();
        let slow = Cell::new(30);
        worker
            .standing
            .renew_at(&|| worker.now(), || {
                worker.ms.set(worker.ms.get() + slow.get());
                worker.sample()
            })
            .unwrap();
        worker.samples.set(0);
        worker.ms.set(99);
        worker.ask().unwrap();
        assert_eq!(worker.samples.get(), 0);
        worker.ms.set(100);
        worker.ask().unwrap();
        assert_eq!(worker.samples.get(), 2);
        // It grew too old while the worker looked for itself.
        worker.samples.set(0);
        worker.ms.set(199);
        let ms = worker.ms.clone();
        worker
            .ask_while(|| {
                ms.set(200);
                Ok(())
            })
            .unwrap();
        assert_eq!(worker.samples.get(), 2);
    }

    #[test]
    fn a_closed_channel_stops_the_next_one_who_asks_and_everybody_after() {
        let worker = Worker::new();
        worker.ask().unwrap();
        worker.closed.set(true);
        assert_eq!(worker.ask(), Err(Broken::Lost));
        worker.closed.set(false);
        assert_eq!(worker.ask(), Err(Broken::Lost));
        assert_eq!(worker.renew(), Err(Broken::Lost));
        assert_eq!(worker.standing.wanted(), Err(Broken::Lost));
    }

    #[test]
    fn a_failed_look_of_anybody_ends_it_for_good() {
        let worker = Worker::new();
        worker.ask().unwrap();
        assert_eq!(
            worker.ask_while(|| Err("another desktop")),
            Err(Broken::Check("another desktop"))
        );
        assert_eq!(worker.ask(), Err(Broken::Lost));

        let worker = Worker::new();
        worker.ask().unwrap();
        let failed = worker
            .standing
            .renew_at(&|| worker.now(), || Err("another sign-in"));
        assert_eq!(failed, Err(Broken::Check("another sign-in")));
        assert_eq!(worker.ask(), Err(Broken::Lost));
    }

    #[test]
    fn a_loss_beside_a_look_counts_for_that_look() {
        let worker = Worker::new();
        worker.ask().unwrap();
        let beside = worker.standing.clone();
        let answer = worker.ask_while(|| {
            let _ = beside.renew(|| Err::<Identity, _>("another sign-in"));
            Ok(())
        });
        assert_eq!(answer, Err(Broken::Lost));
    }

    #[test]
    fn a_question_to_the_console_keeps_nobody_waiting_and_revives_nothing() {
        let worker = Worker::new();
        worker.ask().unwrap();
        // Everybody goes on while the console is asked, and the watch does not notice.
        let (beside, answers) = (worker.standing.clone(), Rc::new(Cell::new(0)));
        let (seen, now) = (answers.clone(), worker.now());
        worker.during.set(Some(Box::new(move || {
            beside
                .recheck_at(&|| now, || Ok::<_, ()>(()), || Ok(identity()))
                .unwrap();
            seen.set(1);
        })));
        worker.renew().unwrap();
        assert_eq!(answers.get(), 1);
        // One who fails meanwhile ends it, whatever the console answers.
        let (beside, now) = (worker.standing.clone(), worker.now());
        worker.during.set(Some(Box::new(move || {
            let _ = beside.recheck_at(&|| now, || Err(()), || Ok(identity()));
        })));
        assert_eq!(worker.renew(), Err(Broken::Lost));
        assert_eq!(worker.ask(), Err(Broken::Lost));
    }

    #[test]
    fn a_single_look_now_and_then_is_not_doubled() {
        let worker = Worker::new();
        let wanted = || worker.standing.wanted().unwrap();
        assert!(!wanted());
        worker.ask().unwrap();
        assert!(!wanted());
        assert!(!wanted());
        worker.ask().unwrap();
        assert!(!wanted());
        for _ in 0..3 {
            worker.ask().unwrap();
            assert!(wanted());
        }
        worker.renew().unwrap();
        assert!(!wanted());
    }
}
