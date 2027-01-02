//! Whether the virtual speakers stay after a disconnect.
//!
//! A game left running keeps them (`hold_sink_while_paused`, nightjar#7) until it ends. Desktop
//! never ends, so kept for it they would leave the PC silent. They stay only for a program that
//! really played while the last device left, so a game started by hand has its sound on reconnect
//! (#226), and only until that program closed its sound.
//!
//! Whoever sits at the PC must hear it: with no stream, their own input (never what a stream or a
//! program injects) gives the speakers back at once, whatever plays or runs.
//!
//! Housekeeping looks who plays before it takes `launch_transition` (`Host::listen_after_desktop`):
//! Windows can take its time to answer, and a launch must not wait for that.

use super::lost_connection::{Pc, Watching};
use butterpollo_win_io::audio_app_route::Player;
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Listen at least this long, whatever the revert delay: a game can be silent for a moment.
const LISTEN: Duration = Duration::from_secs(1);
/// How often to look during [`LISTEN`], and for the rest of a longer revert delay.
const LOOK_EVERY: Duration = Duration::from_millis(250);
const LOOK_AGAIN_EVERY: Duration = Duration::from_secs(1);
/// How often to look whether the program that played still has its sound open: that can take hours.
const HOLD_LOOK_EVERY: Duration = Duration::from_secs(2);
/// A program that opens its sound anew, for another device or a level, has it back by then.
const CLOSED_FOR: Duration = Duration::from_secs(10);

/// What played on the virtual speakers since the last stream left them.
#[derive(Default)]
pub(crate) struct DesktopSound {
    heard: BTreeSet<u32>,
    next_look: Option<Instant>,
    /// Since when none of the programs heard has its sound open there.
    closed_since: Option<Instant>,
    told: bool,
    /// Watches the PC's own keyboard and mouse while the speakers are idle.
    person: Option<Person>,
    // The sample can itself be unavailable, as for a display lease.
    pub(super) slept: Option<Option<Duration>>,
    retry_at: Option<Instant>,
}

struct Person {
    used: Arc<AtomicBool>,
    watching: Box<dyn Watching>,
}

impl super::Host {
    /// Capture sleep at retention, before sleep itself can disconnect the stream.
    pub(crate) fn audio_stream_started(&self) {
        if cfg!(windows) {
            let slept = self.lost_connections.slept();
            self.desktop_sound.lock().unwrap().slept = Some(slept);
        }
    }
}

impl DesktopSound {
    /// Whether it is time to look who plays.
    pub(super) fn due(&self, now: Instant) -> bool {
        self.next_look.is_none_or(|at| now >= at)
    }

    /// The last stream left. As with a kept display, sleep or a locked
    /// desktop ends the wait even if a game still has its sound open.
    pub(super) fn release_reason(&mut self, pc: &dyn Pc, now: Instant) -> Option<&'static str> {
        if cfg!(windows) {
            if pc.locked() != Some(false) {
                return Some("Windows is locked or its lock state is unavailable");
            }
            let now_slept = pc.slept();
            let (Some(before), Some(slept)) = (*self.slept.get_or_insert(now_slept), now_slept)
            else {
                return Some("Windows does not say whether the PC slept");
            };
            if slept.saturating_sub(before) > Duration::from_secs(1) {
                return Some("the PC slept");
            }
        }
        if let Some(person) = &self.person {
            if person.used.load(Ordering::Acquire) {
                return Some("somebody uses the PC");
            }
            return (cfg!(windows) && !person.watching.sees()).then_some("the input watch stopped");
        }
        if self.retry_at.is_some_and(|at| now < at || !cfg!(windows)) {
            return None;
        }
        let used = Arc::new(AtomicBool::new(false));
        match pc.watch(used.clone()) {
            Ok(watching) => {
                let already_used = used.load(Ordering::Acquire);
                self.person = Some(Person { used, watching });
                if already_used {
                    return Some("somebody uses the PC");
                }
            }
            Err(error) => {
                tracing::warn!("the PC's own keyboard and mouse cannot be watched: {error:#}");
                if self.retry_at.is_some() {
                    return Some("the input watch could not start");
                }
                self.retry_at = Some(now + LOOK_AGAIN_EVERY);
            }
        }
        None
    }

    /// A watch runs: housekeeping goes on until it is dropped.
    pub(crate) fn watching(&self) -> bool {
        self.person.is_some()
    }

    /// Takes in the programs with their sound open on the speakers `idle` after the last stream
    /// left them. `delay` as in [`Self::holds`].
    pub(super) fn note(
        &mut self,
        now: Instant,
        idle: Duration,
        delay: Duration,
        players: &[Player],
    ) {
        let listening = idle < delay.max(LISTEN);
        self.next_look = Some(
            now + if idle < LISTEN {
                LOOK_EVERY
            } else if listening {
                LOOK_AGAIN_EVERY
            } else {
                HOLD_LOOK_EVERY
            },
        );
        if listening {
            self.heard
                .extend(players.iter().filter(|p| p.sounding).map(|p| p.pid));
        }
        if players.iter().any(|p| self.heard.contains(&p.pid)) {
            self.closed_since = None;
        } else {
            self.closed_since.get_or_insert(now);
        }
    }

    /// Whether the speakers stay, `idle` after the last stream left them. `delay` is how long
    /// they stay in any case (`dd_config_revert_delay`).
    pub(super) fn holds(&mut self, now: Instant, idle: Duration, delay: Duration) -> bool {
        if idle < delay.max(LISTEN) {
            return true;
        }
        let holds = !self.heard.is_empty()
            && self
                .closed_since
                .is_none_or(|since| now.saturating_duration_since(since) < CLOSED_FOR);
        if !holds {
            tracing::info!(
                "nothing plays after the disconnect from Desktop; the PC gets its own speakers back"
            );
        } else if !std::mem::replace(&mut self.told, true) {
            tracing::info!(
                pids = ?self.heard,
                "a program still plays after the disconnect from Desktop; keeping the virtual speakers for it"
            );
        }
        holds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_config::config::Config;
    use butterpollo_win_io::audio_route::Route;
    use std::sync::Mutex;

    /// The PC's own keyboard and mouse: `used` is set as somebody uses them.
    #[derive(Default)]
    struct FakePc {
        used: Mutex<Option<Arc<AtomicBool>>>,
        /// The watches that run now.
        watches: Arc<()>,
        refuses: AtomicBool,
        asleep: AtomicBool,
        locked: AtomicBool,
        unknown_lock: AtomicBool,
        unknown_sleep: AtomicBool,
        stopped: Arc<AtomicBool>,
    }
    struct FakeWatch(#[allow(dead_code)] Arc<()>, Arc<AtomicBool>);
    impl Watching for FakeWatch {
        fn sees(&self) -> bool {
            !self.1.load(Ordering::Acquire)
        }
    }
    impl Pc for FakePc {
        fn locked(&self) -> Option<bool> {
            (!self.unknown_lock.load(Ordering::Acquire))
                .then(|| self.locked.load(Ordering::Acquire))
        }
        fn slept(&self) -> Option<Duration> {
            if self.unknown_sleep.load(Ordering::Acquire) {
                return None;
            }
            Some(Duration::from_secs(
                if self.asleep.load(Ordering::Acquire) {
                    5
                } else {
                    0
                },
            ))
        }
        fn watch(&self, used: Arc<AtomicBool>) -> anyhow::Result<Box<dyn Watching>> {
            anyhow::ensure!(!self.refuses.load(Ordering::Acquire), "no raw input");
            *self.used.lock().unwrap() = Some(used);
            Ok(Box::new(FakeWatch(
                self.watches.clone(),
                self.stopped.clone(),
            )))
        }
    }
    impl FakePc {
        fn watching(&self) -> bool {
            Arc::strong_count(&self.watches) > 1
        }
        /// Somebody touches the keyboard or mouse.
        fn use_it(&self) {
            self.used
                .lock()
                .unwrap()
                .as_ref()
                .expect("a watch runs")
                .store(true, Ordering::Release);
        }
    }

    /// A host whose device was on Desktop or in a game and left at `start`.
    struct Left {
        fixture: Fixture,
        start: Instant,
        pc: Arc<FakePc>,
    }
    impl Left {
        fn desktop(settings: &str) -> Self {
            Self::app(settings, &butterpollo_session::state::App::desktop())
        }
        fn game(settings: &str) -> Self {
            let mut game = butterpollo_session::state::App::desktop();
            game.cmd = "game.exe".into();
            Self::app(settings, &game)
        }
        fn app(settings: &str, app: &butterpollo_session::state::App) -> Self {
            let fixture = Fixture::new();
            let host = &fixture.host;
            let pc = Arc::new(FakePc::default());
            host.lost_connections.use_pc(pc.clone());
            // The default everywhere but on a Mac (`holds_sink_while_paused`), unless `settings`
            // says otherwise: the first value counts.
            let settings = format!("{settings}\nhold_sink_while_paused=true");
            *host.config.write().unwrap() = Config::parse(&settings).unwrap();
            let running =
                crate::process::RunningApp::with_environment(app, Default::default()).unwrap();
            assert_eq!(running.is_desktop(), app.cmd.is_empty());
            *host.current_app.lock().unwrap() = Some(running);
            *host.app_audio.lock().unwrap() = Some(Arc::new(Route::detached(&host.directory)));
            let start = Instant::now();
            // The first round only notices that nobody streams.
            host.reap_idle_audio_at(start);
            Self { fixture, start, pc }
        }
        /// Whether the virtual speakers are still there `ms` after the device left, with
        /// `players` on them now: (pid, sounding).
        fn held(&self, ms: u64, players: &[(u32, bool)]) -> bool {
            let players = players
                .iter()
                .map(|&(pid, sounding)| Player { pid, sounding })
                .collect();
            self.round(ms, |_| Ok(players));
            self.fixture.host.app_audio.lock().unwrap().is_some()
        }
        /// One round of housekeeping.
        fn round(&self, ms: u64, players: impl FnOnce(&str) -> anyhow::Result<Vec<Player>>) {
            let now = self.start + Duration::from_millis(ms);
            self.fixture.host.listen_after_desktop_at(now, players);
            self.fixture.host.reap_idle_audio_at(now);
        }
    }

    #[test]
    fn a_disconnect_from_desktop_gives_the_pc_its_speakers_back() {
        // A chat program has its sound open but plays none.
        let left = Left::desktop("");
        for ms in [0, 1000, 2000, 2900] {
            assert!(left.held(ms, &[(7, false)]), "{ms}");
        }
        assert!(!left.held(3000, &[(7, false)]));

        // Without a revert delay it still listens for a second.
        let left = Left::desktop("dd_config_revert_delay=0");
        assert!(left.held(0, &[]));
        assert!(left.held(900, &[]));
        assert!(!left.held(1000, &[]));

        // Speakers that cannot be read are not kept.
        let left = Left::desktop("");
        for ms in [0, 3000] {
            left.round(ms, |_| anyhow::bail!("the device is gone"));
        }
        assert!(left.fixture.host.app_audio.lock().unwrap().is_none());
    }

    #[test]
    fn a_game_started_by_hand_from_desktop_keeps_its_sound_for_the_reconnect() {
        let left = Left::desktop("");
        assert!(left.held(0, &[(7, false), (9, false)]));
        assert!(left.held(1000, &[(7, false), (9, true)]));
        // Silent from here on, as a paused game is; and closed for a moment, as at a level load.
        assert!(left.held(3000, &[(7, false), (9, false)]));
        assert!(left.held(3_600_000, &[(9, false)]));
        assert!(left.held(3_602_000, &[]));
        assert!(left.held(3_605_000, &[(9, false)]));
        // Another program that starts to play now does not count for it.
        assert!(left.held(4_000_000, &[(7, true)]));
        assert!(left.held(4_009_000, &[(7, true)]));
        assert!(!left.held(4_010_000, &[(7, true)]));
    }

    /// Housekeeping asks ten times a second, and each look at the programs asks Windows.
    #[test]
    fn a_program_that_plays_for_hours_is_looked_at_only_now_and_then() {
        let (mut sound, start) = (DesktopSound::default(), Instant::now());
        let looks = std::cell::Cell::new(0);
        let mut looks_until = |from: u64, to: u64| {
            looks.set(0);
            for ms in (from..to).step_by(100) {
                let idle = Duration::from_millis(ms);
                let (now, delay) = (start + idle, Duration::from_secs(3));
                if sound.due(now) {
                    looks.set(looks.get() + 1);
                    let playing = Player {
                        pid: 9,
                        sounding: true,
                    };
                    sound.note(now, idle, delay, &[playing]);
                }
                assert!(sound.holds(now, idle, delay));
            }
            looks.get()
        };
        assert_eq!(looks_until(0, 3000), 6);
        assert_eq!(looks_until(3000, 63_000), 30);
    }

    /// Windows can take its time to say who plays, and a launch must not wait for that.
    #[test]
    fn nothing_is_locked_while_windows_is_asked_who_plays() {
        let left = Left::desktop("");
        let host = &left.fixture.host;
        let asked = std::cell::Cell::new(false);
        // A launch is on its way, so housekeeping does not get past its lock.
        let launching = host.launch_transition.lock().unwrap();
        host.listen_after_desktop_at(left.start, |_| {
            asked.set(true);
            assert!(host.current_app.try_lock().is_ok());
            assert!(host.app_audio.try_lock().is_ok());
            assert!(host.app_audio_idle_since.try_lock().is_ok());
            assert!(host.desktop_sound.try_lock().is_ok());
            Ok(vec![Player {
                pid: 9,
                sounding: true,
            }])
        });
        drop(launching);
        assert!(asked.get());
        assert!(left.held(4000, &[(9, false)]));
    }

    #[test]
    fn somebody_at_the_pc_gets_the_speakers_back_at_once() {
        // Even while a program still plays, and before the revert delay is over.
        for (played, used_at) in [(9, 5000), (9, 100)] {
            let left = Left::desktop("");
            assert!(left.held(0, &[(played, true)]));
            left.pc.use_it();
            assert!(!left.held(used_at, &[(played, true)]), "{used_at}");
            assert!(!left.pc.watching(), "the watch ends with the speakers");
        }
    }

    #[test]
    fn somebody_at_the_pc_hears_the_game_that_still_runs() {
        let left = Left::game("dd_config_revert_delay=0");
        // Nobody is there: the PC stays silent, for hours too.
        assert!(left.held(0, &[]));
        assert!(left.held(3_600_000, &[]));
        assert!(left.pc.watching());
        left.pc.use_it();
        assert!(!left.held(3_600_100, &[]));
        assert!(!left.pc.watching(), "the watch ends with the speakers");
        assert!(left.fixture.host.current_app.lock().unwrap().is_some());

        // The device returns and takes the virtual speakers anew; what was typed before counts
        // for nothing once it leaves again.
        let host = &left.fixture.host;
        let stream = Arc::new(Route::detached(&host.directory));
        *host.app_audio.lock().unwrap() = Some(stream.clone());
        assert!(left.held(3_700_000, &[]));
        assert!(!left.pc.watching(), "nobody is watched during a stream");
        drop(stream);
        assert!(left.held(3_700_100, &[]));
        assert!(left.held(7_200_000, &[]));

        // Without the setting they go by the delay alone, and nobody is watched.
        let left = Left::game("hold_sink_while_paused=false");
        assert!(left.held(0, &[]));
        assert!(!left.pc.watching());
        assert!(!left.held(3000, &[]));
    }

    #[test]
    fn what_was_typed_while_a_device_streamed_counts_for_nothing() {
        let left = Left::desktop("");
        assert!(left.held(0, &[(9, true)]));
        left.pc.use_it();
        // The device is back before housekeeping looked; its stream ends the watch.
        let stream = left.fixture.host.app_audio.lock().unwrap().clone();
        assert!(left.held(100, &[(9, true)]));
        assert!(!left.pc.watching());
        drop(stream);
        assert!(left.held(200, &[(9, true)]));
        // It plays on while the host listens again, so the speakers stay for it.
        assert!(left.held(1200, &[(9, true)]));
        assert!(left.held(3_600_000, &[(9, true)]));
        left.pc.use_it();
        assert!(!left.held(3_600_100, &[(9, true)]));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_pc_that_cannot_be_watched_keeps_them_as_before() {
        let left = Left::desktop("");
        left.pc.refuses.store(true, Ordering::Release);
        // The watch of the first round is replaced by one that cannot start.
        *left.fixture.host.desktop_sound.lock().unwrap() = Default::default();
        assert!(left.held(0, &[(9, true)]));
        assert!(left.held(3_600_000, &[(9, true)]));
        assert!(!left.pc.watching());

        let left = Left::game("");
        left.pc.refuses.store(true, Ordering::Release);
        *left.fixture.host.desktop_sound.lock().unwrap() = Default::default();
        assert!(left.held(3_600_000, &[]));
    }

    #[cfg(windows)]
    #[test]
    fn paused_speakers_remember_sleep_during_a_stream_even_without_a_lock() {
        let left = Left::game("");
        let host = &left.fixture.host;
        let stream = host.app_audio.lock().unwrap().clone();
        *host.desktop_sound.lock().unwrap() = Default::default();
        host.audio_stream_started();
        assert!(left.held(100, &[]));
        left.pc.asleep.store(true, Ordering::Release);
        assert!(left.held(200, &[]), "a live stream still owns the speakers");
        drop(stream);
        assert!(!left.held(300, &[]));
    }

    #[cfg(windows)]
    #[test]
    fn paused_speakers_release_when_the_watch_dies_or_windows_cannot_report_state() {
        for failure in 0..3 {
            let left = Left::game("");
            assert!(left.pc.watching());
            [
                &left.pc.unknown_lock,
                &left.pc.unknown_sleep,
                &*left.pc.stopped,
            ][failure]
                .store(true, Ordering::Release);
            assert!(!left.held(100, &[]));
            assert!(!left.pc.watching());
        }
    }

    #[cfg(windows)]
    #[test]
    fn paused_speakers_return_after_sleep_or_lock() {
        for sleep in [true, false] {
            let left = Left::game("");
            let pc = &left.pc;
            if sleep {
                pc.asleep.store(true, Ordering::Release);
            } else {
                pc.locked.store(true, Ordering::Release);
            }
            assert!(!left.held(100, &[]));
            assert!(!pc.watching());
        }
    }

    #[cfg(windows)]
    #[test]
    fn paused_speakers_retry_the_watch_then_release_if_it_stays_down() {
        for recovers in [false, true] {
            let left = Left::game("");
            left.pc.refuses.store(true, Ordering::Release);
            *left.fixture.host.desktop_sound.lock().unwrap() = Default::default();
            assert!(left.held(0, &[]));
            assert!(!left.pc.watching());
            left.pc.refuses.store(!recovers, Ordering::Release);
            assert_eq!(left.held(1000, &[]), recovers);
            assert_eq!(left.pc.watching(), recovers);
            if recovers {
                left.pc.use_it();
                assert!(!left.held(1100, &[]));
            }
        }
        let left = Left::desktop("");
        left.pc.refuses.store(true, Ordering::Release);
        *left.fixture.host.desktop_sound.lock().unwrap() = Default::default();
        assert!(left.held(0, &[(9, true)]));
        assert!(!left.held(3_600_000, &[(9, true)]));
        assert!(!left.pc.watching());
    }

    /// Speakers a launch has just taken are not idle: only housekeeping, which waits for the
    /// launch, starts to count.
    #[test]
    fn a_look_during_a_launch_does_not_start_the_clock() {
        let left = Left::desktop("");
        let host = &left.fixture.host;
        *host.app_audio.lock().unwrap() = Some(Arc::new(Route::detached(&host.directory)));
        host.listen_after_desktop_at(left.start, |_| unreachable!("nobody left these speakers"));
        assert!(left.held(60_000, &[]));
        assert!(!left.held(63_000, &[]));
    }

    #[test]
    fn a_reconnect_listens_again_at_the_next_disconnect() {
        let left = Left::desktop("");
        assert!(left.held(0, &[(9, true)]));
        assert!(left.held(4000, &[(9, false)]));
        let stream = left.fixture.host.app_audio.lock().unwrap().clone();
        assert!(left.held(5000, &[(9, false)]));
        drop(stream);
        // The game is silent throughout this time.
        assert!(left.held(6000, &[(9, false)]));
        assert!(left.held(8900, &[(9, false)]));
        assert!(!left.held(9000, &[(9, false)]));
    }
}
