//! Background games share the isolated Windows provider, never a user's
//! Work attachment. Only an adapter with private game media and controller
//! routing may own the launch. A workspace catalog alone is insufficient.

pub mod adapter;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;
#[cfg(test)]
mod start_tests;
pub(super) mod windows;

use crate::{
    state::{Launch, Session, Shared},
    stream::Media,
};
use butterpollo_config::config::Config;
use butterpollo_session::{
    nucleus::mode::{self, Closed, Facts},
    state::{Client, SECOND_SCREEN_SUFFIX},
    workstation::game::{
        Game,
        pad::Port,
        play::{Since, Status},
        refusal::{End, Refusal},
    },
    workstation::setup::WorkstationProvisioning,
};
use butterpollo_win_io::input::PrivatePads;
use std::sync::Arc;

/// Every launch, even a reconnect or a new Work provider, gets a fresh
/// stream UUID. Keep its owner and UUID together while a Quit is queued.
#[derive(Clone, Debug)]
pub struct IsolatedStart {
    pub app_id: u32,
    pub client: String,
    pub id: String,
    pub opening: bool,
}

/// Installed by a verified game-capable provider only. Check is read-only,
/// including for Continue here. Start owns its transport and cleanup and
/// must recheck the paired device, approved game and private routes before
/// publishing. The ordinary monitor, audio and input paths are never used.
/// It calls `begun` once `quit`, `stop_start` and Work know about the start:
/// a Windows session takes long to open, and other launches go on meanwhile.
pub trait BackgroundGames: Send + Sync {
    fn check(&self, client: &Client, game: &Game) -> Result<(), &'static str>;
    fn start(
        &self,
        host: &Shared,
        launch: Launch,
        game: Game,
        size: (u32, u32),
        begun: &mut dyn FnMut(),
    ) -> anyhow::Result<Launch>;
    /// Carry the whole stream of a launch that `start` marked isolated.
    /// Returns once it is over. The host has no other way to serve it.
    fn stream(&self, _media: &Media, _session: &Arc<Session>) -> anyhow::Result<()> {
        anyhow::bail!(Refusal::NotReady)
    }
    /// Where that stream's controller input goes.
    fn port(&self) -> Option<Port> {
        None
    }
    /// Each start, including a return to the same game, supersedes earlier
    /// device requests. Reading this must never wait for the worker.
    fn latest_start(&self) -> Option<IsolatedStart> {
        None
    }
    /// End only `client`'s game from that start. May wait for Windows,
    /// so never ask while holding a lock others need.
    fn quit_at(&self, _client: &str, _start: &str) -> bool {
        false
    }
    /// Give up the start under way if `may` allows it for its client. Never
    /// waits. False when no such start runs.
    fn stop_start(&self, _may: &dyn Fn(&str) -> bool) -> bool {
        false
    }
    /// The PC's owner or the stopping host ends whatever runs. `why` is what
    /// its device is told.
    fn stop(&self, _why: End) {}
    /// Names the game that runs, starts or closes. Every start of a game gets a new name.
    fn play(&self) -> Option<String> {
        None
    }
    /// [`Self::stop`] for the game named `play` alone. False when that is not the last one here.
    fn stop_play(&self, _play: &str, _why: End) -> bool {
        false
    }
    /// A game that starts or closes right now has no status yet.
    fn busy(&self) -> bool {
        false
    }
    fn status(&self) -> Option<Status> {
        None
    }
}

/// Private game transport provisioned with the isolated worker. The
/// transport keeps its lease until its last media and input task exits.
pub trait PrivateGames: Send + Sync {
    /// Never waits: Work asks this while it holds its own locks.
    fn busy(&self) -> bool;
    /// Taken before the checks of a start, which ends with the first stop
    /// after it.
    fn since(&self) -> Since;
    /// Whether this game could start now. Opens and changes nothing.
    fn check(&self, host: &Shared, client: &Client, game: &Game) -> Result<(), Refusal>;
    fn open(
        &self,
        host: &Shared,
        launch: Launch,
        game: Game,
        size: (u32, u32),
        since: Since,
        begun: &mut dyn FnMut(),
    ) -> anyhow::Result<Launch>;
    fn stream(&self, media: &Media, session: &Arc<Session>) -> anyhow::Result<()>;
    fn port(&self) -> Port;
    fn latest_start(&self) -> Option<IsolatedStart>;
    fn quit_at(&self, client: &str, start: &str) -> bool;
    #[cfg(test)]
    fn quit(&self, client: &str) -> bool {
        self.latest_start()
            .is_some_and(|start| self.quit_at(client, &start.id))
    }
    fn stop_start(&self, may: &dyn Fn(&str) -> bool) -> bool;
    fn stop(&self, why: End);
    fn play(&self) -> Option<String>;
    fn stop_play(&self, play: &str, why: End) -> bool;
    fn status(&self) -> Option<Status>;
    /// Stop delivery at once, from any thread and without waiting.
    fn interrupt(&self);
}

/// What an isolated stream fixes, whatever the host, device or app chose.
/// The game's worker sends encrypted packets only, has no microphone, and
/// ends its stream when the device's address changes.
pub fn isolate(config: &mut Config) {
    for (key, value) in [
        ("lan_encryption_mode", "2"),
        ("wan_encryption_mode", "2"),
        ("stream_mic", "false"),
        ("client_roaming", "false"),
    ] {
        config.values.insert(key.into(), value.into());
    }
}

/// Why no background game can start on this PC now, None if one can. What a single device, game or
/// moment adds to it, such as Work in use or a controller at the PC, only its launch finds out.
pub fn closed(h: &Shared) -> Option<Closed> {
    let (chosen, folder) = {
        let config = h.config.read().unwrap_or_else(|e| e.into_inner());
        let chosen = mode::parse(config.get(mode::KEY, ""));
        (chosen, crate::nucleus::configured(&config))
    };
    let mut facts = Facts::default();
    match chosen {
        Ok(mode::Mode::Workstation) if h.background_games.get().is_some() => return None,
        Ok(mode::Mode::Workstation) => facts = work_facts(h),
        Ok(mode::Mode::Nucleus) => {
            use crate::nucleus::Install;
            facts.helper_runs = h.nucleus.unavailable().is_none();
            facts.helper = matches!(
                h.nucleus.install(&folder),
                Install::Installed(_) | Install::Configured(_)
            );
        }
        Err(_) => {}
    }
    Closed::of(&chosen, facts)
}

/// What Workstation needs before it can check itself, as this PC stands now.
pub(super) fn work_facts(h: &Shared) -> Facts {
    use butterpollo_win_io::workstation::{Edition, windows_edition};
    #[cfg(any(test, feature = "test-support"))]
    if let Some(facts) = *h.work_setup.pretended.lock().unwrap() {
        return facts;
    }
    Facts {
        windows_home: windows_edition() == Some(Edition::Home),
        // A check whose child session Windows is just closing isn't over: it can be repeated.
        checking: super::services::checking(&h.directory) || super::services::still_closing(h),
        ..setup_facts(super::services::provisioning(h).ok(), PrivatePads::lately)
    }
}

/// What the saved setup chose, None if it can't be read: then nothing is said to be missing, and
/// the page for Workstations tells what is wrong. `driver` is asked only once the rest is chosen.
fn setup_facts(setup: Option<WorkstationProvisioning>, driver: fn() -> bool) -> Facts {
    let Some(setup) = setup else {
        return Facts {
            workstation: true,
            games: true,
            driver: true,
            ..Default::default()
        };
    };
    let games = setup.background_games && setup.playback;
    Facts {
        workstation: setup.enabled,
        games,
        driver: setup.enabled && games && driver(),
        ..Default::default()
    }
}

#[test]
fn the_saved_setup_says_what_is_missing_and_an_unreadable_one_nothing() {
    let setup = |enabled, background_games, playback| {
        Some(WorkstationProvisioning {
            enabled,
            background_games,
            playback,
            ..Default::default()
        })
    };
    let why = |setup, driver: fn() -> bool| {
        Closed::of(&Ok(mode::Mode::Workstation), setup_facts(setup, driver)).unwrap()
    };
    let unasked = || panic!("the driver decides nothing here");
    assert_eq!(
        why(setup(false, true, true), unasked),
        Closed::NoWorkstation
    );
    assert_eq!(why(setup(true, false, true), unasked), Closed::GamesOff);
    assert_eq!(why(setup(true, true, false), unasked), Closed::GamesOff);
    assert_eq!(why(setup(true, true, true), || false), Closed::NoDriver);
    assert_eq!(why(setup(true, true, true), || true), Closed::NotReady);
    assert_eq!(why(None, unasked), Closed::NotReady);
}

/// Let a test stand on a PC of another kind, with [`Facts`] of its own.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend(h: &Shared, facts: Facts) {
    *h.work_setup.pretended.lock().unwrap() = Some(facts);
}

/// What a browser is told, which can't play these games.
pub(crate) const MAIN_SCREEN: &str =
    "Start an isolated background game from the paired device's main screen.";

pub(crate) fn checked(
    host: &Shared,
    launch: &Launch,
) -> Result<(Arc<dyn BackgroundGames>, Game), &'static str> {
    let provider = host
        .background_games
        .get()
        .ok_or_else(|| closed(host).unwrap_or(Closed::NotReady).refusal())?;
    if host.work_access.disconnect_pending() || host.launch_stopped() {
        return Err(
            "The second desktop is disconnecting. Try the background game again after it finishes.",
        );
    }
    if launch.guest().is_some()
        || launch.is_guest_room()
        || launch.client.is_webrtc()
        || launch.client.uuid.ends_with(SECOND_SCREEN_SUFFIX)
    {
        return Err(MAIN_SCREEN);
    }
    let target = Game::select(mode::Mode::Workstation, &launch.client.uuid, launch.app_id)
        .ok_or("Choose a game in the library for background streaming.")?;
    provider.check(&launch.client, &target)?;
    Ok((provider, target))
}

/// Dedicated game routes are provisioned independently of Work grants.
pub(super) struct Registered(pub std::sync::Weak<crate::state::Host>);

impl Registered {
    fn with<T>(&self, run: impl FnOnce(&Shared, &dyn PrivateGames) -> T) -> Option<T> {
        let h = self.0.upgrade()?;
        let runtime = h.work_runtime.get()?;
        let games = runtime.resources.services.games()?;
        Some(run(&h, games))
    }
}

impl BackgroundGames for Registered {
    fn check(&self, client: &Client, game: &Game) -> Result<(), &'static str> {
        let not_ready = Refusal::NotReady.text();
        let h = self.0.upgrade().ok_or(not_ready)?;
        let runtime = h.work_runtime.get().ok_or(not_ready)?;
        if !runtime.game_available() || h.work_access.disconnect_pending() {
            return Err(Refusal::WorkOpen.text());
        }
        if !adapter::permitted(&h, client) {
            return Err(Refusal::NotAllowed.text());
        }
        runtime
            .resources
            .services
            .games()
            .ok_or(not_ready)?
            .check(&h, client, game)
            .map_err(Refusal::text)
    }
    fn start(
        &self,
        h: &Shared,
        launch: Launch,
        game: Game,
        size: (u32, u32),
        begun: &mut dyn FnMut(),
    ) -> anyhow::Result<Launch> {
        use butterpollo_session::session::{Role, Transport};
        let runtime = h
            .work_runtime
            .get()
            .ok_or_else(|| anyhow::anyhow!(Refusal::NotReady))?;
        let games = runtime
            .resources
            .services
            .games()
            .ok_or_else(|| anyhow::anyhow!(Refusal::NotReady))?;
        let since = games.since();
        // Held for the whole start: Work and updates wait until it is done.
        let _admission = runtime.admission.try_lock().map_err(|_| {
            if games.busy() {
                Refusal::Closing
            } else {
                Refusal::WorkOpen
            }
        })?;
        let (_, fresh) = checked(h, &launch).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            fresh.id() == game.id()
                && self.0.ptr_eq(&Arc::downgrade(h))
                && launch.transport == Transport::GameStream
                && launch.role == Role::Stream
                && launch.background == Some(true)
                && launch.nucleus.is_none()
                && !launch.host_audio
                && !launch.mic_only()
                && size.0 > 0
                && size.1 > 0,
            Refusal::NotReady
        );
        games.open(h, launch, fresh, size, since, begun)
    }
    fn stream(&self, media: &Media, session: &Arc<Session>) -> anyhow::Result<()> {
        self.with(|_, games| games.stream(media, session))
            .unwrap_or_else(|| anyhow::bail!(Refusal::NotReady))
    }
    fn port(&self) -> Option<Port> {
        self.with(|_, games| games.port())
    }
    fn latest_start(&self) -> Option<IsolatedStart> {
        self.with(|_, games| games.latest_start()).flatten()
    }
    fn quit_at(&self, client: &str, start: &str) -> bool {
        self.with(|_, games| games.quit_at(client, start))
            .unwrap_or(false)
    }
    fn stop_start(&self, may: &dyn Fn(&str) -> bool) -> bool {
        self.with(|_, games| games.stop_start(may)).unwrap_or(false)
    }
    fn stop(&self, why: End) {
        self.with(|_, games| games.stop(why));
    }
    fn play(&self) -> Option<String> {
        self.with(|_, games| games.play()).flatten()
    }
    fn stop_play(&self, play: &str, why: End) -> bool {
        self.with(|_, games| games.stop_play(play, why))
            .unwrap_or(false)
    }
    fn busy(&self) -> bool {
        self.with(|_, games| games.busy()).unwrap_or(false)
    }
    fn status(&self) -> Option<Status> {
        self.with(|_, games| games.status()).flatten()
    }
}
