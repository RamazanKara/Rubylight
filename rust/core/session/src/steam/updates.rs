//! What Steam still has to download for installed apps, from their manifests.
//!
//! `appmanifest_<id>.acf` holds `StateFlags` (Steam's `EAppState` bits) with `BytesToDownload` and
//! `BytesDownloaded`. Steam rewrites it as an update comes and goes, so a caller asks again when it
//! needs the state: a manifest is parsed again only when its size or time moved. A manifest that
//! can't be read, or says nothing this knows, gives no state rather than a guess.
use super::{
    MANIFESTS_SETTLE, StampCache, Vdf, libraries, manifest_appid_from_name, manifests, read_capped,
    safe_install_dir,
};
use rubylight_native_api::library::{GameUpdate, Library, UpdateState};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{LazyLock, PoisonError},
    time::SystemTime,
};

const UNINSTALLED: u64 = 1;
const UPDATE_REQUIRED: u64 = 1 << 1;
const UPDATE_RUNNING: u64 = 1 << 8;
const UPDATE_PAUSED: u64 = 1 << 9;
const UPDATE_STARTED: u64 = 1 << 10;
const UNINSTALLING: u64 = 1 << 11;
/// Any of these with nothing against it: the app has an update to finish.
const PENDING: u64 = UPDATE_REQUIRED | UPDATE_RUNNING | UPDATE_STARTED;

/// The part of a manifest this module reads.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Manifest {
    folder: String,
    pending: Option<Pending>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    flags: u64,
    total: Option<u64>,
    done: Option<u64>,
}

impl Pending {
    fn of(state: &Vdf, flags: u64) -> Option<Self> {
        let number = |key: &str| state.get(key).and_then(Vdf::number);
        if flags & PENDING == 0 || flags & (UNINSTALLED | UNINSTALLING) != 0 {
            return None;
        }
        // Steam writes 0 until it has compared the versions.
        let total = number("BytesToDownload").filter(|bytes| *bytes > 0);
        Some(Self {
            flags,
            total,
            done: total.map(|total| number("BytesDownloaded").unwrap_or(0).min(total)),
        })
    }
    /// `steam_running`: the flags stay as they were when Steam is closed in the middle of an
    /// update, so only a running Steam is updating anything.
    fn update(self, steam_running: bool) -> GameUpdate {
        let state = if self.flags & UPDATE_PAUSED != 0 {
            UpdateState::Paused
        } else if self.flags & (UPDATE_RUNNING | UPDATE_STARTED) != 0 && steam_running {
            UpdateState::Updating
        } else {
            UpdateState::Waiting
        };
        GameUpdate {
            state,
            bytes_total: self.total,
            bytes_done: self.done,
        }
    }
}

/// The manifests read so far. One that changed a moment ago may change again with the same time,
/// so it is kept only once it is older than [`MANIFESTS_SETTLE`].
static READ: LazyLock<StampCache<Manifest>> = LazyLock::new(Default::default);

/// The manifest of `appid`, or `None` when it is damaged, another app's or can't be read.
fn manifest(path: &Path, appid: u32) -> Option<Manifest> {
    let metadata = std::fs::metadata(path).ok()?;
    let stamp = (metadata.len(), metadata.modified().ok()?);
    if let Some((last, manifest)) = READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(path)
        && *last == stamp
    {
        return Some(manifest.clone());
    }
    let (document, complete) = Vdf::parse_status(&read_capped(path).ok()?);
    if !complete || document.entries().len() != 1 {
        return None;
    }
    let state = document.get("AppState")?;
    if state.get("appid").and_then(Vdf::number) != Some(u64::from(appid)) {
        return None;
    }
    let manifest = Manifest {
        folder: state.get("installdir").and_then(Vdf::text)?.to_owned(),
        pending: Pending::of(state, state.get("StateFlags")?.number()?),
    };
    let settled = SystemTime::now()
        .duration_since(stamp.1)
        .is_ok_and(|age| age >= MANIFESTS_SETTLE);
    if settled {
        READ.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.to_owned(), (stamp, manifest.clone()));
    }
    Some(manifest)
}

/// No complete manifest for the installed game was readable this time.
#[derive(Debug, PartialEq, Eq)]
pub struct ManifestUnavailable;

/// Poll only the launched app. A complete manifest with no update clears the curtain's
/// previous sample immediately. During a rewrite, the caller can briefly keep that sample.
pub fn launch_update(
    roots: &[PathBuf],
    appid: u32,
    steam_running: impl FnOnce() -> bool,
) -> Result<Option<GameUpdate>, ManifestUnavailable> {
    let name = format!("appmanifest_{appid}.acf");
    for apps in libraries(roots) {
        if let Some(copy) = manifest(&apps.join(&name), appid)
            && safe_install_dir(&apps, &copy.folder).is_some()
        {
            return Ok(copy.pending.map(|pending| pending.update(steam_running())));
        }
    }
    Err(ManifestUnavailable)
}

/// What Steam still has to download for the `wanted` apps; an app that is up to date, not
/// installed or not readable is not in it. `steam_running` is asked only when an app has an
/// update.
pub fn updates(
    roots: &[PathBuf],
    wanted: &BTreeSet<u32>,
    steam_running: impl FnOnce() -> bool,
) -> BTreeMap<u32, GameUpdate> {
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    // An app moved to another library can leave its old manifest behind for a while.
    let mut found: BTreeMap<u32, Vec<(PathBuf, Manifest)>> = BTreeMap::new();
    for steamapps in libraries(roots) {
        for path in manifests(&steamapps) {
            let Some(appid) = manifest_appid_from_name(&path).filter(|id| wanted.contains(id))
            else {
                continue;
            };
            if let Some(manifest) = manifest(&path, appid) {
                found
                    .entry(appid)
                    .or_default()
                    .push((steamapps.clone(), manifest));
            }
        }
    }
    let pending: Vec<(u32, Pending)> = found
        .into_iter()
        .filter(|(_, copies)| copies.iter().any(|(_, copy)| copy.pending.is_some()))
        .filter_map(|(appid, copies)| {
            // The copy the library lists: the first whose folder is there.
            let (_, copy) = copies
                .into_iter()
                .find(|(steamapps, copy)| safe_install_dir(steamapps, &copy.folder).is_some())?;
            Some((appid, copy.pending?))
        })
        .collect();
    if pending.is_empty() {
        return BTreeMap::new();
    }
    let running = steam_running();
    pending
        .into_iter()
        .map(|(appid, pending)| (appid, pending.update(running)))
        .collect()
}

/// The Steam app a library's `game_id` (`steam:570`) names.
fn app_of(game_id: Option<&str>) -> Option<u32> {
    game_id?.strip_prefix("steam:")?.parse().ok()
}

/// The Steam apps `library` lists, for [`updates`].
pub fn apps_of(library: &Library) -> BTreeSet<u32> {
    library
        .games
        .iter()
        .filter(|game| game.installed != Some(false))
        .filter_map(|game| app_of(game.game_id.as_deref()))
        .collect()
}

/// Puts `updates` on the library's games. After the revision is made: a running download must not
/// make every client read the library again.
pub fn add_updates(library: &mut Library, updates: &BTreeMap<u32, GameUpdate>) {
    for game in &mut library.games {
        game.update = app_of(game.game_id.as_deref())
            .filter(|_| game.installed != Some(false))
            .and_then(|appid| updates.get(&appid).copied());
    }
}
