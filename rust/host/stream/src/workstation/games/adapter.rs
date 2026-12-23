//! Behind [`PrivateGames`]: the one background game, the thread that looks
//! after it, and the loop that carries its stream. What touches Windows sits
//! behind [`Screen`], [`Sound`] and [`Pads`].

use super::{PrivateGames, Refusal};
use crate::{
    nvhttp::wait_for_teardown,
    state::{Launch, Session, Shared},
    stream::{Media, audio_encoder::launch_channels},
};
use anyhow::{Result, anyhow, bail};
use butterpollo_config::config::Config;
use butterpollo_session::{
    nucleus::generic,
    state::{App, Client, LAUNCH_APPS, device_uuid},
    workstation::game::{
        Game,
        desk::Reel,
        fit::Entry,
        pad::Port,
        play::{Desk, Gate, Pads, Pass, Plays, Since, Sound, Stage, Status, Want},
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
pub type Vet = Box<dyn Fn(&App, &str) -> Result<(), Refusal> + Send + Sync>;

pub struct Adapter<D, S, P> {
    me: Weak<Self>,
    plays: Mutex<Plays<D, S, P>>,
    gate: Gate,
    port: Port,
    vet: Vet,
    kept: AtomicBool,
    /// The start under way. Never held across a wait.
    starting: Mutex<Option<Starting>>,
    /// The device of the last start. Nobody else can have a game here.
    player: Mutex<String>,
}

struct Starting {
    /// The client, not only its device: a second screen counts for itself.
    client: String,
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
        let start = self.0.starting().take();
        if let Some(start) = start
            && start.quit
        {
            self.0.plays().quit(device_uuid(&start.client));
        }
    }
}

/// Still paired as it was when it launched, and allowed to start apps.
pub(super) fn permitted(h: &Shared, client: &Client) -> bool {
    client.allows(LAUNCH_APPS)
        && h.paired.read().is_ok_and(|paired| {
            paired.clients.iter().any(|c| {
                c.enabled && c.uuid == client.uuid && c.cert == client.cert && c.perm == client.perm
            })
        })
}

fn entry(app: &App) -> Result<String, Refusal> {
    let command = app.cmd.trim();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Entry {
        exe: crate::nucleus::executable(app),
        arguments: butterpollo_win_io::process::command_arguments(command),
        windows: &windows,
    }
    .game()
}

/// The checks of [`Vet`] on this PC.
pub fn vet(app: &App, exe: &str) -> Result<(), Refusal> {
    let (found, anti_cheat) = butterpollo_win_io::user_folder::as_user(|| {
        (
            std::path::Path::new(exe).is_file(),
            generic::anti_cheat(&generic::Setup::new(exe, &app.name, None)).is_some(),
        )
    })
    .map_err(|_| Refusal::Session)?;
    if !found {
        return Err(Refusal::NoExecutable);
    }
    if anti_cheat {
        return Err(Refusal::AntiCheat);
    }
    let name = crate::nucleus::file_name(exe);
    let open = crate::process::session_processes().map_err(|_| Refusal::Session)?;
    if open.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
        return Err(Refusal::AlreadyOpen);
    }
    Ok(())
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
            plays: Mutex::new(plays),
            port,
            vet,
            kept: AtomicBool::new(false),
            starting: Mutex::default(),
            player: Mutex::default(),
        })
    }

    fn starting(&self) -> MutexGuard<'_, Option<Starting>> {
        self.starting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn player(&self) -> MutexGuard<'_, String> {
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
        // Half a frame's time to send a picture in, as a burst of a whole
        // one overruns a wireless link.
        let spread = Duration::from_secs(500) / s.config.fps_millihz().max(1);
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
            let due = reel.due().ok_or_else(|| {
                tracing::warn!("the background game's next picture has no time");
                Refusal::Picture
            })?;
            if due <= now && outbox.packets.is_empty() {
                reel.picture(now, &mut packets)?;
                note(s, &packets);
                outbox.fill(packets.drain(..), Instant::now(), spread);
                continue;
            }
            let next = due.min(outbox.next.unwrap_or(due));
            butterpollo_win_graphics::timing::wait(
                next.saturating_duration_since(Instant::now()).min(NAP),
            );
        }
        Ok(())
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

/// One picture on its way out, spread evenly over part of a frame.
#[derive(Default)]
struct Outbox {
    packets: VecDeque<Vec<u8>>,
    next: Option<Instant>,
    gap: Duration,
}

impl Outbox {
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
        if self.starting().is_some() {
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
        if let Some(start) = &*self.starting() {
            return Err(if device_uuid(&start.client) == device {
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
        if !launch.rtsp_encrypted || !launch.options.keys().any(|key| key.starts_with("rl")) {
            bail!(Refusal::Client);
        }
        if launch_channels(&launch.options) != 2 {
            bail!(Refusal::Surround);
        }
        let app = Self::app(h, game.id())?;
        let exe = entry(&app)?;
        let want = Want {
            device: device_uuid(&launch.client.uuid).to_owned(),
            app: game.id(),
        };
        launch.isolated = true;
        {
            let mut starting = self.starting();
            if starting.is_some() {
                bail!(Refusal::Closing);
            }
            *starting = Some(Starting {
                client: launch.client.uuid.clone(),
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
            plays.busy()
        };
        if !returning {
            (self.vet)(&app, &exe)?;
        }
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
        {
            let mut plays = self.plays();
            plays.tick();
            if returning && !plays.busy() {
                // The game exited meanwhile, so this is a start like any other.
                (self.vet)(&app, &exe)?;
            }
            if !plays.busy() {
                (*self.player()).clone_from(&want.device);
            }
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
            let mut sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if stands() {
                sessions.queue(launch.clone())
            } else {
                Err(Refusal::Cancelled.into())
            }
        };
        match queued {
            Ok(canceled) => drop(canceled),
            Err(error) => {
                self.plays().detach(&launch.id);
                return Err(error);
            }
        }
        drop(named);
        tracing::info!(client = %launch.client.name, app = %app.name, returning, "background game ready in its own Windows session");
        Ok(launch)
    }

    fn stream(&self, media: &Media, s: &Arc<Session>) -> Result<()> {
        let carried = self.carry(media, s);
        // Input and delivery are over before anything is torn down.
        let end = self.plays().detach(&s.launch.id);
        tracing::info!(client = %s.launch.client.name, ?end, ?carried, "background game stream over");
        match (end.text(), carried) {
            (Some(text), _) if end == End::GameClosed => {
                s.launch.warnings.set("background_game", text);
                Ok(())
            }
            (Some(text), _) => Err(anyhow!(text)),
            (None, Err(refusal)) if !s.stopping() => Err(refusal.into()),
            _ => Ok(()),
        }
    }

    fn port(&self) -> Port {
        self.port.clone()
    }

    fn quit(&self, client: &str) -> bool {
        // A start can take long, so its own thread cleans up behind it.
        if let Some(start) = &mut *self.starting() {
            let mine = device_uuid(&start.client) == device_uuid(client);
            if mine {
                start.quit = true;
                self.gate.stop();
            }
            return mine;
        }
        // Without waiting for somebody else's game to close.
        let mine = *self.player() == device_uuid(client);
        mine && self.plays().quit(device_uuid(client))
    }

    fn stop_start(&self, may: &dyn Fn(&str) -> bool) -> bool {
        let stopped = self.starting().as_ref().is_some_and(|s| may(&s.client));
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

    fn status(&self) -> Option<Status> {
        self.plays.try_lock().ok()?.status()
    }

    fn interrupt(&self) {
        self.gate.stop();
    }
}

#[cfg(test)]
mod tests;
