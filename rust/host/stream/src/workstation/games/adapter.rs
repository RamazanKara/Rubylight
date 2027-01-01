//! Behind [`PrivateGames`]: the one background game, the thread that looks
//! after it, and the loop that carries its stream. What touches Windows sits
//! behind [`Screen`], [`Sound`] and [`Pads`].

use super::{IsolatedStart, PrivateGames, Refusal};
use crate::{
    controller_sessions,
    quit::{release_parked_pads, wait_for_teardown},
    state::{Launch, Session, Shared},
    stream::{Media, audio_encoder::launch_channels},
};
use anyhow::{Result, anyhow, bail};
use butterpollo_config::config::Config;
use butterpollo_media_policy::network_pacing;
use butterpollo_session::{
    nucleus::generic,
    state::{App, Client, LAUNCH_APPS, device_uuid},
    workstation::game::{
        Game,
        desk::Reel,
        fit::{self, CardMemory, Entry, Target, room},
        pad::Port,
        play::{Desk, Ended, Gate, Pads, Pass, Plays, Since, Sound, Stage, Status, Want},
        refusal::End,
    },
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How often the running game is looked after.
const LOOK: Duration = Duration::from_millis(500);
/// How long a connected device may take to send its first media ping.
const PING: Duration = Duration::from_secs(10);
/// The loop's longest nap. Sound is due every 5 ms.
const NAP: Duration = Duration::from_millis(1);
/// How long a question waits while the game is being looked after.
const ANSWER: Duration = Duration::from_secs(1);

/// What the desk needs of a launch beyond its device and app. All of it is
/// the host's own knowledge.
pub struct Order {
    pub exe: String,
    pub size: (u32, u32),
    pub config: Config,
}

/// The open session as a source of pictures and sound.
pub trait Screen: Desk + Send {
    /// Before a fresh start.
    fn order(&mut self, order: Order);
    /// Give the worker the format this stream agreed on, and open the game's
    /// window for it. No other stream may still be open.
    fn stream(
        &mut self,
        at: Stage,
        session: &Arc<Session>,
        pass: Pass,
    ) -> Result<Box<dyn Reel>, Refusal>;
}

/// Reads the game's files, as the signed-in user and never as SYSTEM.
pub type Vet = Box<dyn Fn(&App, &Target) -> Result<String, Refusal> + Send + Sync>;

pub struct Adapter<D, S, P> {
    me: Weak<Self>,
    plays: Mutex<Plays<D, S, P>>,
    gate: Gate,
    ended: Ended,
    port: Port,
    vet: Vet,
    kept: AtomicBool,
    /// The latest attempt and whether it is still opening. Never held across a wait.
    start: Mutex<Option<Start>>,
    /// The last start of a game. Nobody else can have one here.
    player: Mutex<Player>,
}

#[derive(Default)]
struct Player {
    device: String,
    /// Names this one game to the console. A device that comes back to it keeps it.
    play: String,
    /// A reconnect keeps the program already pinned, even after a library sync.
    exe: String,
}

struct Start {
    starts: Arc<crate::quit::starts::Starts>,
    launch: IsolatedStart,
    /// Its device quit meanwhile, so nothing of the game may stay.
    quit: bool,
}

/// Names the start under way until it is over.
struct Named<'a, D: Screen + 'static, S: Sound + Send + 'static, P: Pads + Send + 'static>(
    &'a Adapter<D, S, P>,
);

impl<D: Screen + 'static, S: Sound + Send + 'static, P: Pads + Send + 'static> Drop
    for Named<'_, D, S, P>
{
    fn drop(&mut self) {
        let quit = {
            let mut last = self.0.start();
            let start = last.as_mut().expect("the named launch");
            start.launch.opening = false;
            start.quit.then(|| start.launch.clone())
        };
        if let Some(launch) = quit {
            self.0.quit_at(&launch.client, &launch.id);
        }
    }
}

/// Still paired as it was when it launched, and allowed to start apps.
pub(super) fn permitted(h: &Shared, client: &Client) -> bool {
    client.allows(LAUNCH_APPS)
        && h.paired.read().is_ok_and(|paired| {
            paired.clients.iter().any(|c| {
                c.active()
                    && c.uuid == client.uuid
                    && c.cert == client.cert
                    && c.perm == client.perm
            })
        })
}

fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

fn entry(app: &App) -> Result<Target, Refusal> {
    if let Some(target) = fit::imported(app) {
        return Ok(target);
    }
    let command = crate::nucleus::command(app).unwrap_or_default();
    Entry {
        exe: crate::nucleus::executable(app),
        arguments: butterpollo_win_io::process::command_arguments(command),
        windows: &windows_folder(),
    }
    .game()
    .map(Target::Direct)
}

/// Read the user's launcher metadata only when actually starting a game.
/// Never ask the launcher to start anything or guess from nearby files.
fn resolve(target: &Target, roots: &[std::path::PathBuf]) -> Result<String, Refusal> {
    match target {
        Target::Direct(exe) => Ok(exe.clone()),
        Target::Playnite(id) => crate::playnite::background_game(id, &windows_folder()),
        Target::Steam(id) => {
            let launch = butterpollo_session::steam::game_executable(*id, roots)
                .map_err(|_| Refusal::NoExecutable)?;
            fit::steam_game(&launch, &windows_folder())
        }
    }
}

/// The checks of [`Vet`] on this PC.
pub fn vet(app: &App, target: &Target) -> Result<String, Refusal> {
    // Discover the signed-in user's Steam installation before impersonation,
    // just as for co-op. Only read manifests and game files as that user.
    let roots = match target {
        Target::Direct(_) => Vec::new(),
        _ => butterpollo_win_io::steam::roots(),
    };
    let exe = butterpollo_win_io::user_folder::as_user(|| {
        let exe = resolve(target, &roots)?;
        let path = std::path::Path::new(&exe);
        if !path.is_file() {
            return Err(Refusal::NoExecutable);
        }
        // A shared Steam folder may also contain an anti-cheat game.
        let steam = if matches!(target, Target::Direct(_)) {
            None
        } else {
            butterpollo_session::steam::library_app(path, "", &roots)
                .map_err(|_| Refusal::NoExecutable)?
        };
        if steam.as_ref().is_some_and(|game| game.vac) {
            return Err(Refusal::AntiCheat);
        }
        if let Target::Steam(id) = target
            && steam.as_ref().is_none_or(|game| game.appid != *id)
        {
            return Err(Refusal::NoExecutable);
        }
        let folder = steam
            .as_ref()
            .and_then(|game| Some((game.appid, game.install_dir.to_str()?)));
        if generic::anti_cheat(&generic::Setup::new(&exe, &app.name, folder)).is_some() {
            return Err(Refusal::AntiCheat);
        }
        Ok(exe)
    })
    .map_err(|_| Refusal::Session)??;
    let name = crate::nucleus::file_name(&exe);
    let open = crate::process::session_processes().map_err(|_| Refusal::Session)?;
    if open.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
        return Err(Refusal::AlreadyOpen);
    }
    let cards = butterpollo_win_graphics::telemetry::card_memory();
    let cards: Vec<_> = cards
        .into_iter()
        .map(|(total, used)| CardMemory { total, used })
        .collect();
    room(&cards)?;
    Ok(exe)
}

impl<D, S, P> Adapter<D, S, P>
where
    D: Screen + 'static,
    S: Sound + Send + 'static,
    P: Pads + Send + 'static,
{
    pub fn new(plays: Plays<D, S, P>, port: Port, vet: Vet) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            gate: plays.gate(),
            ended: plays.ended(),
            plays: Mutex::new(plays),
            port,
            vet,
            kept: AtomicBool::new(false),
            start: Mutex::default(),
            player: Mutex::default(),
        })
    }

    fn start(&self) -> MutexGuard<'_, Option<Start>> {
        self.start.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn player(&self) -> MutexGuard<'_, Player> {
        self.player.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For a question that must not wait for a start or an end.
    fn answer(&self) -> Result<MutexGuard<'_, Plays<D, S, P>>, Refusal> {
        let until = Instant::now() + ANSWER;
        loop {
            match self.plays.try_lock() {
                Ok(plays) => return Ok(plays),
                Err(TryLockError::Poisoned(plays)) => return Ok(plays.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => return Err(Refusal::Closing),
            }
        }
    }

    fn plays(&self) -> MutexGuard<'_, Plays<D, S, P>> {
        self.plays.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why a stream is over, without waiting for whoever closes its game already.
    fn why(&self, launch: &str, failed: bool) -> End {
        loop {
            match self.plays.try_lock() {
                Ok(mut plays) => return plays.why(launch, failed),
                Err(TryLockError::Poisoned(plays)) => {
                    return plays.into_inner().why(launch, failed);
                }
                Err(TryLockError::WouldBlock) => {}
            }
            if let Some(end) = self.ended.of(launch) {
                return end;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn app(h: &Shared, id: u32) -> Result<App, Refusal> {
        h.apps
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|app| app.id() == id)
            .cloned()
            .ok_or(Refusal::NoExecutable)
    }

    /// Look after the game until it is gone, also while nobody plays.
    fn keep(&self) -> bool {
        if self.kept.swap(true, Ordering::AcqRel) {
            return true;
        }
        let me = self.me.clone();
        let started = std::thread::Builder::new()
            .name("background game".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(LOOK);
                    let Some(me) = me.upgrade() else { return };
                    let mut plays = me.plays();
                    plays.tick();
                    if !plays.busy() {
                        // Under the lock, so the next start sees it.
                        if let Some(start) = me.start().as_ref().filter(|s| !s.launch.opening) {
                            start.starts.remove(&start.launch.client, &start.launch.id);
                        }
                        me.kept.store(false, Ordering::Release);
                        return;
                    }
                }
            })
            .is_ok();
        if !started {
            self.kept.store(false, Ordering::Release);
        }
        started
    }

    fn carry(&self, media: &Media, s: &Arc<Session>) -> Result<(), Refusal> {
        let id = &s.launch.id;
        let (mut reel, pass) = {
            let mut plays = self.plays();
            let (at, pass) = plays.attach(id).map_err(|_| Refusal::Cancelled)?;
            let reel = plays.desk().stream(at, s, pass.clone())?;
            self.port.bind(id, pass.clone());
            (reel, pass)
        };
        let started = Instant::now();
        let mut outbox = Outbox::default();
        let mut packets = Vec::new();
        while !s.stopping() && pass.holds() {
            let now = Instant::now();
            let Some(screen) = media.media_peer(id, false) else {
                if started.elapsed() >= PING {
                    return Err(Refusal::Client);
                }
                butterpollo_win_graphics::timing::wait(Duration::from_millis(5));
                continue;
            };
            if let Some(speaker) = media.media_peer(id, true) {
                reel.sound(&mut packets)?;
                for packet in packets.drain(..) {
                    media.send_media(true, &packet, speaker);
                }
            }
            outbox.send(now, |packet| media.send_media(false, packet, screen));
            let due = outbox.next_due(|| reel.due()).ok_or_else(|| {
                tracing::warn!("the background game's next picture has no time");
                Refusal::Picture
            })?;
            // Looked at anew: a window that has failed names the time at which it was asked, and
            // only the call at that time ends the stream.
            let now = Instant::now();
            if due <= now && outbox.packets.is_empty() {
                reel.picture(now, &mut packets)?;
                note(s, &packets);
                let spread = spread(&packets, s.config.fps_millihz(), s.paced_bitrate());
                outbox.fill(packets.drain(..), Instant::now(), spread);
                continue;
            }
            butterpollo_win_graphics::timing::wait(
                due.saturating_duration_since(Instant::now()).min(NAP),
            );
        }
        Ok(())
    }
}

/// What the device of a stream that is over reads. `Ok` where nothing failed.
fn words(end: End, carried: Result<(), Refusal>, s: &Session) -> Result<()> {
    match (end.text(), carried) {
        // The worker ends with the session, and its last word says why.
        (
            _,
            Err(
                refusal @ (Refusal::ControllerCame
                | Refusal::ControllersChanged
                | Refusal::SoundChanged),
            ),
        ) if matches!(
            end,
            End::Left
                | End::SessionLost
                | End::ControllerCame
                | End::ControllersChanged
                | End::SoundLost
        ) =>
        {
            Err(refusal.into())
        }
        (Some(text), _) if end == End::GameClosed => {
            s.launch.warnings.set("background_game", text);
            Ok(())
        }
        (Some(text), _) => Err(anyhow!(text)),
        // A stream that failed is stopping as well, and still says why. One whose device
        // left or quit has nothing to say.
        (None, Err(refusal))
            if end != End::Quit && !(refusal == Refusal::Cancelled && s.stopping()) =>
        {
            Err(refusal.into())
        }
        _ => Ok(()),
    }
}

/// For the console's card of this stream.
fn note(s: &Session, picture: &[Vec<u8>]) {
    if picture.is_empty() {
        return;
    }
    let bytes: usize = picture.iter().map(Vec::len).sum();
    s.stats.frames.fetch_add(1, Ordering::Relaxed);
    s.stats
        .packets
        .fetch_add(picture.len() as u64, Ordering::Relaxed);
    s.stats.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
}

/// How long a picture takes to leave, as a burst of a whole one overruns a wireless link: at the
/// pace an ordinary stream keeps on a Wi-Fi link it knows nothing about, and at most half a frame.
/// A small picture given the time of a large one would arrive late for nothing.
fn spread(picture: &[Vec<u8>], fps_millihz: u32, kbps: u32) -> Duration {
    let half = Duration::from_secs(500) / fps_millihz.max(1);
    let bits = picture
        .iter()
        .map(|packet| packet.len() as u64 * 8)
        .sum::<u64>();
    let pace = network_pacing::rate_bps(0, kbps, 0, true, 0);
    half.min(Duration::from_nanos(
        bits.saturating_mul(1_000_000_000) / pace,
    ))
}

/// One picture on its way out, spread evenly over part of a frame.
#[derive(Default)]
struct Outbox {
    packets: VecDeque<Vec<u8>>,
    next: Option<Instant>,
    gap: Duration,
}

impl Outbox {
    // Until the last packet goes out we cannot take another picture. An overdue
    // capture would keep the loop spinning between packets.
    fn next_due(&self, picture: impl FnOnce() -> Option<Instant>) -> Option<Instant> {
        self.next.or_else(picture)
    }

    fn fill(&mut self, packets: impl Iterator<Item = Vec<u8>>, now: Instant, spread: Duration) {
        self.packets.extend(packets);
        self.gap = spread / u32::try_from(self.packets.len()).unwrap_or(u32::MAX).max(1);
        self.next = (!self.packets.is_empty()).then_some(now);
    }

    /// Everything that is due. A late wake-up catches up at once.
    fn send(&mut self, now: Instant, mut send: impl FnMut(&[u8])) {
        while let Some(next) = self.next
            && next <= now
        {
            let Some(packet) = self.packets.pop_front() else {
                break;
            };
            send(&packet);
            self.next = (!self.packets.is_empty()).then(|| next + self.gap);
        }
    }
}

impl<D, S, P> PrivateGames for Adapter<D, S, P>
where
    D: Screen + 'static,
    S: Sound + Send + 'static,
    P: Pads + Send + 'static,
{
    fn since(&self) -> Since {
        self.gate.since()
    }

    fn busy(&self) -> bool {
        if self.start().as_ref().is_some_and(|s| s.launch.opening) {
            return true;
        }
        match self.plays.try_lock() {
            Ok(plays) => plays.busy(),
            // A start or an end is under way.
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Poisoned(plays)) => plays.into_inner().busy(),
        }
    }

    fn check(&self, h: &Shared, client: &Client, game: &Game) -> Result<(), Refusal> {
        entry(&Self::app(h, game.id())?)?;
        let device = device_uuid(&client.uuid);
        if let Some(start) = self.start().as_ref().filter(|s| s.launch.opening) {
            return Err(if device_uuid(&start.launch.client) == device {
                Refusal::Closing
            } else {
                Refusal::OtherPlayer
            });
        }
        self.answer()?.check(&Want {
            device: device.to_owned(),
            app: game.id(),
        })
    }

    fn open(
        &self,
        h: &Shared,
        mut launch: Launch,
        game: Game,
        size: (u32, u32),
        since: Since,
        begun: &mut dyn FnMut(),
    ) -> Result<Launch> {
        // Nightjar alone sends parameters of ours. Moonlight takes neither
        // whole frames nor encrypted sound, and would only find out after
        // the game is up.
        if !launch.rtsp_encrypted || !launch.options.nightjar {
            bail!(Refusal::Client);
        }
        if launch_channels(launch.options.surround_audio_info) != 2 {
            bail!(Refusal::Surround);
        }
        let app = Self::app(h, game.id())?;
        let target = entry(&app)?;
        let want = Want {
            device: device_uuid(&launch.client.uuid).to_owned(),
            app: game.id(),
        };
        launch.isolated = true;
        {
            let mut last = self.start();
            if last.as_ref().is_some_and(|s| s.launch.opening) {
                bail!(Refusal::Closing);
            }
            *last = Some(Start {
                starts: h.starts.clone(),
                launch: IsolatedStart {
                    app_id: launch.app_id,
                    client: launch.client.uuid.clone(),
                    id: launch.id.clone(),
                    opening: true,
                },
                quit: false,
            });
        }
        let named = Named(self);
        // Another launch names itself to `stop_launch` once this one lets go.
        let stopped = h.launch_cancellation();
        begun();
        let client = launch.client.clone();
        let stands = || {
            since.holds()
                && !stopped.as_ref().is_some_and(|stop| stop.requested())
                && !h.stop.load(Ordering::Acquire)
                && !h.work_access.disconnect_pending()
        };
        let config = crate::stream::effective_config(h, &launch)?;
        let returning = {
            let plays = self.plays();
            plays.check(&want)?;
            if !plays.busy() {
                *self.player() = Player {
                    device: want.device.clone(),
                    play: uuid::Uuid::new_v4().to_string(),
                    exe: String::new(),
                };
            }
            plays.busy()
        };
        let vet = || {
            if matches!(target, Target::Playnite(_)) && !config.boolean("playnite_enabled", true) {
                return Err(Refusal::NoExecutable);
            }
            (self.vet)(&app, &target)
        };
        let mut exe = if returning {
            self.player().exe.clone()
        } else {
            vet()?
        };
        // This device's previous stream gives way, and has to be gone before
        // its worker can open the window again.
        let (canceled, ending) = {
            let mut sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            // Under this lock: a newer launch of this device stops this one
            // before it queues itself, and must not be replaced.
            if !stands() {
                bail!(Refusal::Cancelled);
            }
            let canceled = sessions.supersede(&launch.client.uuid, launch.role);
            let ending: Vec<String> = sessions
                .active
                .values()
                .filter(|s| s.launch.client.uuid == launch.client.uuid && s.stopping())
                .map(|s| s.launch.id.clone())
                .collect();
            (canceled, ending)
        };
        drop(canceled);
        if !wait_for_teardown(&h.sessions, &ending, Duration::from_secs(5)) {
            bail!(Refusal::Closing);
        }
        // A stream that is over leaves its controllers plugged in for a while, and the game would
        // read them. One that was interrupted keeps them: then the game stays closed.
        let running = {
            let mut plays = self.plays();
            plays.tick();
            plays.busy()
        };
        if !running {
            let kept = controller_sessions::expected(h, Some(&launch.client.uuid));
            if let Err(error) = release_parked_pads(h, &kept) {
                tracing::warn!(%error, "an ended stream's controllers are still there for the background game");
            }
        }
        {
            let mut plays = self.plays();
            plays.tick();
            if returning && !plays.busy() {
                // The game exited meanwhile, so this is a start like any other.
                exe = vet()?;
                self.player().play = uuid::Uuid::new_v4().to_string();
            }
            self.player().exe.clone_from(&exe);
            plays.desk().order(Order { exe, size, config });
            let started = plays.begin(want, &launch.id, &|| stands() && permitted(h, &client));
            // Also after a failure: somebody has to ask again until Windows
            // confirms the sign-out.
            if plays.busy() && !self.keep() {
                plays.stop(End::HostStopping);
                bail!(Refusal::Session);
            }
            started.map_err(|refusal| {
                if refusal == Refusal::NotAllowed && permitted(h, &client) {
                    Refusal::Cancelled
                } else {
                    refusal
                }
            })?;
        }
        // Its client connects from now on.
        launch.created = Instant::now();
        let queued = {
            let paired = h.paired.read().unwrap();
            let mut sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(current) = paired
                .clients
                .iter()
                .find(|c| c.uuid == client.uuid && c.cert == client.cert)
                && current.active()
                && stands()
            {
                launch.client.refresh_access(current);
                sessions.queue(launch.clone())
            } else {
                Err(Refusal::Cancelled.into())
            }
        };
        match queued {
            Ok(canceled) => drop(canceled),
            Err(error) => {
                let mut plays = self.plays();
                if stopped.as_ref().is_some_and(|signal| signal.requested()) {
                    plays.quit(&client.uuid);
                } else {
                    plays.detach(&launch.id);
                }
                return Err(error);
            }
        }
        drop(named);
        tracing::info!(client = %launch.client.name, app = %app.name, returning, "background game ready in its own Windows session");
        Ok(launch)
    }

    fn stream(&self, media: &Media, s: &Arc<Session>) -> Result<()> {
        let carried = self.carry(media, s);
        let failed = carried.is_err_and(|refusal| refusal != Refusal::Cancelled);
        let end = self.why(&s.launch.id, failed);
        tracing::info!(client = %s.launch.client.name, ?end, ?carried, "background game stream over");
        let words = words(end, carried, s);
        // The device hears it now: closing the game takes seconds.
        match &words {
            Err(error) => s.fail_with(error),
            Ok(()) => {
                s.explained();
                s.stop();
            }
        }
        // Input and delivery are over before anything is torn down.
        self.plays().detach(&s.launch.id);
        words
    }

    fn port(&self) -> Port {
        self.port.clone()
    }

    fn latest_start(&self) -> Option<IsolatedStart> {
        let start = self.start().as_ref()?.launch.clone();
        (start.opening || self.busy()).then_some(start)
    }

    fn quit_at(&self, client: &str, expected: &str) -> bool {
        // A start can take long, so its own thread cleans up behind it.
        if let Some(start) = self.start().as_mut().filter(|s| s.launch.opening) {
            let mine = expected == start.launch.id
                && device_uuid(&start.launch.client) == device_uuid(client);
            if mine {
                start.quit = true;
                self.gate.stop();
            }
            return mine;
        }
        // Without waiting for somebody else's game to close.
        if self.player().device != device_uuid(client) {
            return false;
        }
        let mut plays = self.plays();
        let current = self
            .start()
            .as_ref()
            .is_some_and(|s| s.launch.id == expected);
        current && plays.quit(device_uuid(client))
    }

    fn stop_start(&self, may: &dyn Fn(&str) -> bool) -> bool {
        // The check and the stop belong to the same start.
        let last = self.start();
        let stopped = last
            .as_ref()
            .is_some_and(|s| s.launch.opening && may(&s.launch.client));
        if stopped {
            self.gate.stop();
        }
        stopped
    }

    fn stop(&self, why: End) {
        // Delivery ends now, even if a start still holds the lock.
        self.gate.stop();
        self.plays().stop(why);
    }

    fn play(&self) -> Option<String> {
        let play = self.player().play.clone();
        (self.busy() && !play.is_empty()).then_some(play)
    }

    fn stop_play(&self, play: &str, why: End) -> bool {
        {
            let player = self.player();
            if play.is_empty() || player.play != play {
                return false;
            }
            self.gate.stop();
        }
        let mut plays = self.plays();
        // It may have ended by itself while this waited, and another one begun.
        if self.player().play == play {
            plays.stop(why);
        }
        true
    }

    fn status(&self) -> Option<Status> {
        self.plays.try_lock().ok()?.status()
    }

    fn interrupt(&self) {
        self.gate.stop();
    }
}

#[cfg(test)]
mod tests;
