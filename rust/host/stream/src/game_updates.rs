//! What a store still has to download for the library's games, and asking it to do so
//! (`docs/native-api.md`, "Updates of games").
//!
//! Only Steam's manifests say so ([`steam::updates`]). They are read when a device reads the
//! library, when it asks for an update and when a game starts. A launch curtain that asked
//! for Steam status samples the launched game's update once a second on its own worker.
use crate::{library, power_action, session_actions::Failure, state::Shared};
use butterpollo_session::{
    native::{self, Scan},
    state::App,
    steam,
};
use rubylight_native_api::{
    error::ErrorCode,
    library::{GameUpdate, Library, UpdateReply, UpdateState},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

#[cfg(not(any(test, feature = "test-support")))]
fn read(_: &Shared, wanted: &BTreeSet<u32>) -> BTreeMap<u32, GameUpdate> {
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    steam::updates(
        &butterpollo_win_io::steam::roots(),
        wanted,
        butterpollo_win_io::steam::is_running,
    )
}

/// Opens a `steam://` link as the signed-in user, as the start of a Steam game does.
#[cfg(not(any(test, feature = "test-support")))]
fn open(_: &Shared, link: &str) -> Result<(), Failure> {
    use butterpollo_win_io::process::{Process, user_environment};
    let nobody = |error: anyhow::Error| {
        Failure::new(
            ErrorCode::NoConsoleUser,
            "Nobody is signed in to Windows on the PC, so Steam can't update the game.",
        )
        .with_detail(format!("{error:#}"))
    };
    let environment = user_environment().map_err(nobody)?;
    Process::shell_detached(link, None, false, &environment)
        .map_err(|error| Failure::internal("open Steam", format!("{error:#}")))
}

/// Tests never read Steam's folders or open a link: what the manifests say, and the links asked
/// for, by profile directory.
#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    use super::*;
    use std::{collections::HashMap, path::PathBuf, sync::LazyLock, sync::Mutex};

    #[derive(Default)]
    struct Pc {
        updates: BTreeMap<u32, GameUpdate>,
        opened: Vec<String>,
    }
    static PCS: LazyLock<Mutex<HashMap<PathBuf, Pc>>> = LazyLock::new(Default::default);
    fn with<T>(h: &Shared, work: impl FnOnce(&mut Pc) -> T) -> T {
        let mut pcs = PCS.lock().unwrap_or_else(PoisonError::into_inner);
        work(pcs.entry(h.directory.clone()).or_default())
    }
    /// What Steam's manifests say from now on.
    pub fn seed(h: &Shared, updates: BTreeMap<u32, GameUpdate>) {
        with(h, |pc| pc.updates = updates);
    }
    /// The links opened so far.
    pub fn opened(h: &Shared) -> Vec<String> {
        with(h, |pc| pc.opened.clone())
    }
    pub(super) fn read(h: &Shared, wanted: &BTreeSet<u32>) -> BTreeMap<u32, GameUpdate> {
        with(h, |pc| {
            pc.updates
                .iter()
                .filter(|(appid, _)| wanted.contains(appid))
                .map(|(appid, update)| (*appid, *update))
                .collect()
        })
    }
    pub(super) fn open(h: &Shared, link: &str) -> Result<(), Failure> {
        with(h, |pc| pc.opened.push(link.to_owned()));
        Ok(())
    }
}
#[cfg(any(test, feature = "test-support"))]
use fake::{open, read};

/// Puts each game's update on the library. Blocks on a few file reads.
pub fn add(h: &Shared, library: &mut Library) {
    let updates = read(h, &steam::apps_of(library));
    steam::add_updates(library, &updates);
}

/// The Steam app behind an app of the library, while it is installed or not known to be gone.
pub(crate) fn steam_app(app: &App, scan: Option<&Scan>) -> Option<u32> {
    let game_id = native::game_id(app, scan)?;
    if scan.and_then(|scan| scan.installed_for(app, &game_id)) == Some(false) {
        return None;
    }
    game_id.strip_prefix("steam:")?.parse().ok()
}

/// Asks the game's store to update it now. Starts no stream, and nothing while the PC is in use:
/// the store's window would come up over the game.
pub fn ask(h: &Shared, install_id: &str) -> Result<UpdateReply, Failure> {
    h.reload_apps();
    let app = h
        .apps
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|app| native::install_id(app).eq_ignore_ascii_case(install_id))
        .cloned()
        .ok_or_else(|| {
            Failure::new(
                ErrorCode::NotFound,
                "This game is not in the PC's library any more.",
            )
        })?;
    let appid = steam_app(&app, library::installed(h).as_ref()).ok_or_else(|| {
        Failure::new(
            ErrorCode::UpdateUnavailable,
            "The PC can only ask Steam to update an installed game.",
        )
    })?;
    let update = read(h, &BTreeSet::from([appid])).remove(&appid);
    let wanted = update
        .is_some_and(|update| matches!(update.state, UpdateState::Waiting | UpdateState::Paused));
    if wanted {
        if let Some(busy) = power_action::busy_beside_gate(h) {
            return Err(Failure::new(ErrorCode::HostInUse, busy.message()));
        }
        open(h, &steam::update_uri(appid))?;
        tracing::info!(app = %app.name, appid, "asked Steam to update a game");
    }
    Ok(UpdateReply {
        asked: wanted,
        update,
    })
}

/// Steam saves bytes downloaded at checkpoints, not throughout a running download.
pub(crate) fn download(
    _h: &Shared,
    appid: u32,
) -> Result<Option<rubylight_protocol::launch_curtain::Download>, steam::ManifestUnavailable> {
    use rubylight_protocol::launch_curtain::{Download, DownloadState};
    #[cfg(any(test, feature = "test-support"))]
    let update = read(_h, &BTreeSet::from([appid])).remove(&appid);
    #[cfg(not(any(test, feature = "test-support")))]
    let update = steam::launch_update(
        &butterpollo_win_io::steam::roots(),
        appid,
        butterpollo_win_io::steam::is_running,
    )?;
    let Some(update) = update else {
        return Ok(None);
    };
    let state = match update.state {
        UpdateState::Updating => DownloadState::Updating,
        UpdateState::Waiting => DownloadState::Waiting,
        UpdateState::Paused => DownloadState::Paused,
        UpdateState::Unknown => return Ok(None),
    };
    let total = update.bytes_total.unwrap_or_default();
    let done = if state == DownloadState::Paused {
        update.bytes_done.unwrap_or_default().min(total)
    } else {
        0
    };
    Ok(Some(Download { state, total, done }))
}

/// Notes in the log that a game that starts now has an update to finish first: what the player
/// then waits for is Steam's download. On its own thread, so the start does not wait.
pub fn note_at_start(h: &Shared, app: &App) {
    let Some(appid) = steam_app(app, None) else {
        return;
    };
    let (h, name) = (h.clone(), app.name.clone());
    let spawned = std::thread::Builder::new()
        .name("game-update-note".into())
        .spawn(move || {
            if let Some(update) = read(&h, &BTreeSet::from([appid])).remove(&appid) {
                tracing::info!(
                    app = %name,
                    appid,
                    state = ?update.state,
                    bytes_total = update.bytes_total,
                    bytes_done = update.bytes_done,
                    "the game that starts has an update to finish first"
                );
            }
        });
    if let Err(error) = spawned {
        tracing::debug!(%error, "the starting game's update was not read");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_curtain_sends_a_byte_count_only_at_a_pause() {
        let f = crate::state::test_support::Fixture::new();
        for (state, done) in [
            (UpdateState::Updating, 0),
            (UpdateState::Waiting, 0),
            (UpdateState::Paused, 123),
        ] {
            fake::seed(
                &f.host,
                [(
                    42,
                    GameUpdate {
                        state,
                        bytes_total: Some(456),
                        bytes_done: Some(123),
                    },
                )]
                .into(),
            );
            let sample = download(&f.host, 42).unwrap().unwrap();
            assert_eq!((sample.done, sample.total), (done, 456));
        }
    }
}
