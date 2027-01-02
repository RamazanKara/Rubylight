//! Which Steam game a stream shows (0x555D), so that Steam on the player's device can use that
//! game's controller layout. Only for a launch that asked and plays at the PC
//! (`extensions::running_game_stream`): the game Steam says runs, and until Steam has named one,
//! the game the launch started. While somebody else has a game of their own on this PC, Steam's
//! answer may be that one, and nobody is told of it.

use super::super::*;
use super::peer::ControlPeer;
use super::socket::ControlSocket;
use rubylight_protocol::running_game::{RUNNING_GAME_MESSAGE_TYPE, encode, is_store_number};
use std::sync::atomic::AtomicU64;

/// How often the PC's Steam is asked, and who else plays. A game takes seconds to start.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Asks Steam off the control thread for as long as the peer holds it.
struct Watch(Arc<AtomicU64>);

/// Steam was not asked yet.
const UNASKED: u64 = u64::MAX;
/// Steam doesn't say, as on a Mac.
const SILENT: u64 = u64::MAX - 1;

impl Watch {
    fn start() -> std::io::Result<Self> {
        if cfg!(target_os = "macos") {
            return Ok(Self(Arc::new(AtomicU64::new(SILENT))));
        }
        let app = Arc::new(AtomicU64::new(UNASKED));
        let told = app.clone();
        std::thread::Builder::new()
            .name("running-game".into())
            .spawn(move || {
                while Arc::strong_count(&told) > 1 {
                    let app = butterpollo_win_io::steam::account::running_app();
                    told.store(app.map_or(SILENT, u64::from), Ordering::Release);
                    std::thread::sleep(LOOK_EVERY);
                }
            })?;
        Ok(Self(app))
    }
}

/// One peer's running game: whether its stream asked, when to look again, what the device was told
/// last, and whether Steam ever named a game.
#[derive(Default)]
pub(in crate::stream) struct PeerGame {
    checked: bool,
    watch: Option<Watch>,
    own: Option<u32>,
    look_at: Option<Instant>,
    told: Option<Option<u32>>,
    named: bool,
}

impl PeerGame {
    /// What the device is told when Steam says `steam` and the launch started the game `own`.
    /// With `others` playing on their own, Steam's game may be theirs.
    fn shown(&mut self, steam: u64, own: Option<u32>, others: bool) -> Option<u32> {
        match u32::try_from(steam) {
            Ok(app) if app != 0 && !others => {
                self.named = true;
                // Not one that was added to this PC's Steam by hand.
                is_store_number(app).then_some(app)
            }
            _ if self.named && !others => None,
            _ => own,
        }
    }
}

/// Match the launcher's Steam imports and links too. A Playnite library match alone
/// does not mean that Steam launched the game.
fn launched_game(app: &butterpollo_session::state::App) -> Option<u32> {
    let entry = serde_json::to_value(app).ok()?;
    butterpollo_session::steam::game_of(&entry).filter(|id| is_store_number(*id))
}

pub(in crate::stream) fn poll(
    h: &Shared,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    mut emit: impl FnMut(&mut ControlPeer, &[u8]) -> bool,
) {
    if !p.running_game.checked {
        p.running_game.checked = true;
        if p.config(h, s)
            .is_ok_and(|config| crate::extensions::running_game_stream(&config, &s.launch))
        {
            // Resolve once, while the entry still describes the launch. A resumed game
            // can keep its previous library ID after a sync.
            let apps = h.apps.read().unwrap_or_else(PoisonError::into_inner);
            p.running_game.own = crate::launch::steps::launch_entry(&apps, s.launch.app_id, None)
                .and_then(launched_game);
            drop(apps);
            p.running_game.watch = Watch::start()
                .inspect_err(|error| tracing::warn!(%error, "the running game is not watched"))
                .ok();
        }
    }
    let Some(watch) = &p.running_game.watch else {
        return;
    };
    let steam = watch.0.load(Ordering::Acquire);
    let now = Instant::now();
    if steam == UNASKED || p.running_game.look_at.is_some_and(|at| now < at) {
        return;
    }
    p.running_game.look_at = Some(now + LOOK_EVERY);
    let Some(others) = others_play(h, s) else {
        return;
    };
    let app = p.running_game.shown(steam, p.running_game.own, others);
    if p.running_game.told == Some(app) {
        return;
    }
    // A failed send leaves it due on the next look.
    if emit(p, &encode(app)) {
        p.running_game.told = Some(app);
    }
}

pub(super) fn send(
    h: &Shared,
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Arc<Session>,
) {
    poll(h, p, s, |p, payload| {
        p.encrypt(s, RUNNING_GAME_MESSAGE_TYPE, payload)
            .is_ok_and(|message| {
                host.peer_mut(peer_id)
                    .send(0, &Packet::new(message, PacketKind::Reliable))
                    .is_ok()
            })
    });
}

/// Whether somebody else has a game of their own on this PC beside this stream. Their game runs on
/// while they are away, and begins before their stream does. None while a game starts or ends.
fn others_play(h: &Shared, own: &Session) -> Option<bool> {
    // This stream plays at the PC, so neither of the two is its own.
    #[cfg(target_os = "linux")]
    if butterpollo_win_io::process::gamescope::reserved() {
        return Some(true);
    }
    let current = h.current_app.try_lock().ok()?;
    if current.as_ref().is_some_and(|app| app.background) {
        return Some(true);
    }
    drop(current);
    let apart = |launch: &Launch| {
        launch.id != own.launch.id && (launch.runs_apart() || launch.background == Some(true))
    };
    let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
    let mut starting = sessions.pending.values().filter(|launch| launch.live());
    let mut streams = sessions.active.values();
    Some(starting.any(apart) || streams.any(|other| apart(&other.launch)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;

    const PORTAL: Option<u32> = Some(620);

    #[test]
    fn a_steam_import_or_launch_link_names_the_game_before_steam_sees_it() {
        use serde_json::json;
        for entry in [
            json!({"name":"Control", "launcher-source":"steam", "launcher-id":"870780"}),
            json!({"name":"Control", "cmd":"steam://rungameid/870780"}),
            json!({"name":"Control", "cmd":"steam://run/870780"}),
        ] {
            let app = serde_json::from_value(entry).unwrap();
            assert_eq!(launched_game(&app), Some(870780));
        }
        for entry in [
            json!({"name":"Control", "launcher-source":"other", "launcher-id":"870780"}),
            json!({"name":"Control", "playnite-steam-id":"870780"}),
            json!({"name":"Control", "steam-id":"3000000000"}),
        ] {
            let app = serde_json::from_value(entry).unwrap();
            assert_eq!(launched_game(&app), None);
        }
    }

    #[test]
    fn the_launchs_game_counts_until_steam_names_one() {
        let mut game = PeerGame::default();
        assert_eq!(game.shown(0, PORTAL, false), PORTAL);
        assert_eq!(game.shown(620, PORTAL, false), PORTAL);
        // Another game was started on the PC, then none runs: not the launch's either.
        assert_eq!(game.shown(730, PORTAL, false), Some(730));
        assert_eq!(game.shown(0, PORTAL, false), None);
    }

    #[test]
    fn a_pc_whose_steam_says_nothing_tells_the_launchs_game() {
        assert_eq!(PeerGame::default().shown(SILENT, PORTAL, false), PORTAL);
        assert_eq!(PeerGame::default().shown(SILENT, None, false), None);
    }

    #[test]
    fn a_game_added_by_hand_has_no_number_another_device_knows() {
        let mut game = PeerGame::default();
        assert_eq!(game.shown(2_476_007_538, None, false), None);
    }

    #[test]
    fn a_game_somebody_else_plays_in_the_background_is_never_told() {
        let mut game = PeerGame::default();
        assert_eq!(game.shown(730, PORTAL, true), PORTAL);
        assert_eq!(game.shown(730, None, true), None);
    }

    #[test]
    fn a_game_of_somebody_elses_is_noticed_before_during_and_after_their_stream() {
        let f = Fixture::new();
        let own = f.session(f.client(u32::MAX), Role::Stream);
        let others = || others_play(&f.host, &own);
        assert_eq!(others(), Some(false));
        let theirs = |id: &str, change: fn(&mut Launch)| {
            let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
            launch.id = id.into();
            change(&mut launch);
            launch
        };
        let sessions = || f.host.sessions.lock().unwrap();
        // Somebody who watches or helps at the PC plays the same game.
        let beside = theirs("beside", |_| {});
        sessions().pending.insert("beside".into(), beside);
        assert_eq!(others(), Some(false));
        let marks: [fn(&mut Launch); 2] = [|l| l.background = Some(true), |l| l.isolated = true];
        for change in marks {
            let starts = theirs("theirs", change);
            sessions().pending.insert("theirs".into(), starts);
            assert_eq!(others(), Some(true), "before their picture");
            sessions().pending.remove("theirs");
            let streams = Session::new(theirs("theirs", change), Default::default());
            sessions().active.insert("theirs".into(), streams);
            assert_eq!(others(), Some(true), "while they stream");
            sessions().active.remove("theirs");
            assert_eq!(others(), Some(false));
        }
        // They are away, and their game runs on.
        let mut app = crate::process::RunningApp::with_environment(
            &butterpollo_session::state::App::desktop(),
            Default::default(),
        )
        .unwrap();
        app.background = true;
        *f.host.current_app.lock().unwrap() = Some(app);
        assert_eq!(others(), Some(true));
        // While a game starts or ends nobody can say, and the control loop doesn't wait for it.
        let busy = f.host.current_app.lock().unwrap();
        assert_eq!(others(), None);
        drop(busy);
        *f.host.current_app.lock().unwrap() = None;
        #[cfg(target_os = "linux")]
        {
            let private = butterpollo_win_io::process::gamescope::reserve(7).unwrap();
            assert_eq!(others(), Some(true), "a private display");
            drop(private);
            assert_eq!(others(), Some(false));
        }
    }
}
