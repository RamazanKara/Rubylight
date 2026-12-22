//! Stream tips for the console's start page (`stream_tips`): which device loses pictures at its
//! bitrate, one lower limit to try, and the way back. The rules are `butterpollo_session::advice`.
//!
//! The streams, the owner's answers and the change being checked are in [`FILE`] in the host's
//! data directory; no names and no addresses. Turning the setting off deletes it. A limit is only
//! ever set or taken back when the owner says so, in the device's own settings as its page in the
//! console saves them. The file is written first and put back when the device cannot be saved, so
//! neither is left without the other.
use crate::{
    state::{Host, Session, Shared},
    stream::{device_config, launch_app},
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::{self, Config};
use butterpollo_media_policy::rtsp::FEC_STATUS_FEATURE;
use butterpollo_session::{
    advice::{self as tips, Applied, Measured, SETTING, Tips},
    device_overrides,
    session::Role,
    session_history::Entry,
    state::{Client, write_json},
};
use rubylight_native_api::advice::{Answer, Finding, Here, Side, mark};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};

/// The tips' file in the profile directory.
pub const FILE: &str = "stream-tips.json";
/// The settings that decide a device's bitrate and what loss does to it. A change of one starts a
/// new page: nothing is said until a stream ran with it.
const DECIDING: [&str; 4] = [
    SETTING,
    "fec_percentage",
    "bitrate_adaptation",
    "stream_preset",
];
/// How long the start page offers Undo. After that the limit is still in the device's settings.
const UNDO_SECONDS: u64 = 14 * 24 * 60 * 60;

const GONE: &str = "This tip no longer applies. Nothing was changed.";
const CHANGED: &str =
    "This device's bitrate limit was changed after the tip. It stays as it is now.";

/// One tip as the console shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tip {
    pub id: String,
    /// The device's name.
    pub device: String,
    /// An earlier tip did not help; `to_kbps` is the way back.
    pub missed: bool,
    pub from_kbps: u32,
    pub to_kbps: u32,
    /// The streams at `from_kbps`, and those at `to_kbps` when there were any.
    pub now: Side,
    pub other: Option<Side>,
}

/// A limit set on a tip that can still be taken back.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Undo {
    pub device: String,
    pub kbps: u32,
}

/// What the start page shows: at most one of the two.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct View {
    pub tip: Option<Tip>,
    pub applied: Option<Undo>,
}

/// The tips and the running streams' lost seconds.
pub struct StreamTips {
    path: PathBuf,
    /// Held while the file is written, so the newest state is always the last one written.
    tips: Arc<Mutex<Tips>>,
    /// By session id: the lost pictures seen so far, and the seconds in which there were new ones.
    lost: Mutex<BTreeMap<String, (u64, u32)>>,
    saving: Mutex<Option<JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Saves `tips`; empty ones leave no file.
fn save(path: &Path, tips: &Tips) -> Result<()> {
    if *tips != Tips::default() {
        return write_json(path, tips).context("the stream tips could not be saved");
    }
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).context("the stream tips could not be deleted")
        }
        _ => Ok(()),
    }
}

fn save_or_warn(path: &Path, tips: &Tips) {
    if let Err(error) = save(path, tips) {
        tracing::warn!(error = %format!("{error:#}"), "stream tips");
    }
}

impl StreamTips {
    /// Reads the tips saved in `directory`; without `enabled` they are deleted.
    pub fn load(directory: &Path, enabled: bool) -> Self {
        let path = directory.join(FILE);
        let tips = match std::fs::read(&path) {
            Ok(bytes) => Tips::parse(&bytes),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(%error, "the stream tips could not be read; they start over");
                }
                Tips::default()
            }
        };
        let loaded = Self {
            path,
            tips: Arc::new(Mutex::new(tips)),
            lost: Mutex::default(),
            saving: Mutex::default(),
        };
        if !enabled {
            loaded.forget();
        }
        loaded
    }

    /// Deletes everything: the owner turned the tips off.
    fn forget(&self) {
        let mut tips = lock(&self.tips);
        *tips = Tips::default();
        save_or_warn(&self.path, &tips);
    }

    /// Notes how many pictures a running stream's device reported lost so far. Called once a
    /// second (`Host::session_tick`).
    pub fn sample(&self, id: &str, lost_pictures: u64) {
        let mut lost = lock(&self.lost);
        let (seen, seconds) = lost.entry(id.to_owned()).or_default();
        if lost_pictures > *seen {
            *seen = lost_pictures;
            *seconds += 1;
        }
    }

    /// Saves on a thread of its own, so a stream's teardown never waits for the disk.
    fn save_later(&self) {
        let (tips, path) = (self.tips.clone(), self.path.clone());
        let thread = std::thread::Builder::new()
            .name("stream-tips".into())
            .spawn(move || save_or_warn(&path, &lock(&tips)));
        match thread {
            Ok(thread) => *lock(&self.saving) = Some(thread),
            Err(error) => {
                tracing::warn!(%error, "the stream tips are saved with the next change");
            }
        }
    }

    /// Waits for the last stream to be saved. For a clean shutdown and for tests.
    pub fn flush(&self) {
        let saving = lock(&self.saving).take();
        if let Some(thread) = saving {
            let _ = thread.join();
        }
    }
}

fn enabled(h: &Host) -> bool {
    h.config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .stream_tips()
}

/// The settings were saved: turned off, the tips go at once.
pub fn settings_saved(h: &Host) {
    if !enabled(h) {
        h.stream_tips.forget();
    }
}

fn app_gives_tips(h: &Host, device: &str) -> bool {
    tips::app_gives_tips(lock(&h.client_agents).get(device).map(String::as_str))
}

fn clients(h: &Host) -> Vec<Client> {
    h.paired
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clients
        .clone()
}

/// The device's own limit as it is saved, or `None` when the layers below decide.
fn own_limit(client: &Client) -> Option<Value> {
    client
        .extra
        .get("config_overrides")?
        .as_object()?
        .iter()
        .find(|(key, value)| {
            config::current_name(key) == SETTING && !value.is_null() && value.as_str() != Some("")
        })
        .map(|(_, value)| value.clone())
}

fn settings_mark(config: &Config) -> String {
    let values: Vec<String> = DECIDING
        .iter()
        .map(|key| config.values.get(*key).cloned().unwrap_or_default())
        .collect();
    mark(&values.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Adds a stream that just ended. Its settings are those of its launch.
pub fn ended(h: &Shared, session: &Session, entry: &Entry) {
    let store = &h.stream_tips;
    let launch = &session.launch;
    let lost = lock(&store.lost).remove(&launch.id);
    if !enabled(h) {
        store.forget();
        return;
    }
    let device = &launch.client.uuid;
    if app_gives_tips(h, device) {
        let mut tips = lock(&store.tips);
        if tips.applied.as_ref().is_some_and(|a| a.device == *device) {
            tips.let_go(now());
            drop(tips);
            store.save_later();
        }
        return;
    }
    let Ok(config) = device_config(h, &launch.client) else {
        return;
    };
    let own_settings = launch_app(h, launch).is_some_and(|app| {
        app.extra
            .get(device_overrides::CONFIG)
            .and_then(Value::as_object)
            .is_some_and(|own| {
                own.iter().any(|(key, value)| {
                    DECIDING.contains(&config::current_name(key))
                        && !value.is_null()
                        && value.as_str() != Some("")
                })
            })
    });
    let asked = match session.config.configured_bitrate_kbps {
        0 => session.config.bitrate_kbps,
        asked => asked,
    };
    let limit = u32::try_from(config.integer(SETTING, 0)).unwrap_or(0);
    let measured = Measured {
        set_kbps: if limit > 0 { asked.min(limit) } else { asked },
        // An app that announced its reports sends one for every picture it repaired or lost, so
        // its silence means none. Without that, no report says nothing.
        lost_seconds: (entry.loss_percent.is_some()
            || session.config.moonlight_features & FEC_STATUS_FEATURE != 0)
            .then(|| lost.map_or(0, |(_, seconds)| seconds)),
        settings: settings_mark(&config),
        own_settings,
        internet: crate::network::reach(launch.peer) == crate::network::Reach::Wan,
    };
    if let Some(record) = tips::record(entry, &measured) {
        lock(&store.tips).add(record, now());
        store.save_later();
    }
}

/// A limit the owner changed since is theirs, and a device whose app gives tips now is the app's:
/// the check ends and nothing is offered for taking back.
fn let_go_of_outdated(h: &Host, clients: &[Client], tips: &mut Tips) {
    let Some(applied) = &tips.applied else {
        return;
    };
    let limit = clients
        .iter()
        .find(|client| client.uuid == applied.device)
        .and_then(own_limit);
    if limit.as_ref().and_then(tips::kbps) != Some(applied.set_kbps)
        || app_gives_tips(h, &applied.device)
    {
        tips.let_go(now());
    }
}

/// The settings now of the device that streamed last: the tips are about that one.
fn here(h: &Shared, clients: &[Client], tips: &Tips) -> Here {
    let settings = tips
        .book
        .records()
        .iter()
        .rev()
        .find(|record| !record.own_settings)
        .and_then(|last| device_of(clients, &last.place.peer))
        .and_then(|client| device_config(h, client).ok())
        .map(|config| settings_mark(&config));
    Here {
        settings: settings.unwrap_or_default(),
        // Adaptive bitrate stays out of this on purpose (`Here::automatic_bitrate`): what is
        // counted was lost although it was at work, and it starts at the same bitrate every time.
        ..Default::default()
    }
}

fn device_of<'a>(clients: &'a [Client], peer: &str) -> Option<&'a Client> {
    clients
        .iter()
        .find(|client| client.enabled && tips::peer(&client.uuid) == peer)
}

/// What there is to say, and about which device, with the bitrates it leads from and to.
fn finding<'a>(
    h: &Host,
    clients: &'a [Client],
    tips: &Tips,
    here: &Here,
) -> Option<(Finding, &'a Client, (u32, u32))> {
    let finding = tips.book.peek(here, now())?;
    let client = device_of(clients, &finding.place.peer)?;
    let target = tips::target(&finding)?;
    (!app_gives_tips(h, &client.uuid)).then_some((finding, client, target))
}

/// What the start page shows now. A tip counts as shown.
pub fn view(h: &Shared) -> View {
    if !enabled(h) {
        h.stream_tips.forget();
        return View::default();
    }
    let streaming = lock(&h.sessions)
        .active
        .values()
        .any(|session| session.launch.role == Role::Stream && !session.stopping());
    if streaming {
        return View::default();
    }
    let mut tips = lock(&h.stream_tips.tips);
    let before = tips.clone();
    let view = look(h, &mut tips);
    if *tips != before {
        save_or_warn(&h.stream_tips.path, &tips);
    }
    view
}

fn look(h: &Shared, tips: &mut Tips) -> View {
    let clients = clients(h);
    let_go_of_outdated(h, &clients, tips);
    let here = here(h, &clients, tips);
    let shown = finding(h, &clients, tips, &here).and_then(|(_, client, _)| {
        let finding = tips.book.show(&here, now())?;
        if tips::helped_after_all(&finding) {
            // Kept, as the owner would answer.
            tips.book.answer(&finding.id, Answer::Dismiss, now());
            return None;
        }
        let (from_kbps, to_kbps) = tips::target(&finding)?;
        Some(Tip {
            device: client.name.clone(),
            missed: finding.missed,
            from_kbps,
            to_kbps,
            now: finding.now,
            other: finding.other,
            id: finding.id,
        })
    });
    tips.settle();
    let applied = tips.applied.as_ref().filter(|applied| {
        shown.is_none() && !applied.seen && now().saturating_sub(applied.at) < UNDO_SECONDS
    });
    let applied = applied.and_then(|applied| {
        let client = clients.iter().find(|c| c.uuid == applied.device)?;
        Some(Undo {
            device: client.name.clone(),
            kbps: applied.set_kbps,
        })
    });
    View {
        tip: shown,
        applied,
    }
}

/// A device's limit to save: from what it was when the owner answered to `to`.
struct Limit {
    device: String,
    from: Option<Value>,
    to: Option<Value>,
}

/// The owner's answer to the tip on show. An error changed nothing.
pub fn answer(h: &Shared, id: &str, answer: Answer) -> Result<View> {
    ensure!(enabled(h), "Stream tips are turned off.");
    let mut tips = lock(&h.stream_tips.tips);
    let mut next = tips.clone();
    let clients = clients(h);
    let_go_of_outdated(h, &clients, &mut next);
    let here = here(h, &clients, &next);
    let (finding, client, (_, to_kbps)) = finding(h, &clients, &next, &here)
        .filter(|(finding, ..)| finding.id == id)
        .context(GONE)?;
    ensure!(next.book.answer(id, answer, now()), GONE);
    let limit = if answer == Answer::Accept {
        let from = own_limit(client);
        let to = if finding.missed {
            next.applied.take().context(GONE)?.previous
        } else {
            next.applied = Some(Applied {
                device: client.uuid.clone(),
                at: now(),
                set_kbps: to_kbps,
                previous: from.clone(),
                seen: false,
            });
            Some(to_kbps.into())
        };
        Some(Limit {
            device: client.uuid.clone(),
            from,
            to,
        })
    } else {
        None
    };
    next.settle();
    commit(h, &mut tips, next, limit)?;
    Ok(look(h, &mut tips))
}

/// The owner is done with the card that offers Undo. The limit stays, and so does the check whether
/// it helped.
pub fn done(h: &Shared) -> Result<View> {
    let mut tips = lock(&h.stream_tips.tips);
    let mut next = tips.clone();
    if let Some(applied) = &mut next.applied {
        applied.seen = true;
        commit(h, &mut tips, next, None)?;
    }
    Ok(look(h, &mut tips))
}

/// Takes back the limit the owner set on a tip: the device gets exactly what it had before. A
/// limit changed since is the owner's and stays.
pub fn undo(h: &Shared) -> Result<View> {
    let mut tips = lock(&h.stream_tips.tips);
    let applied = tips.applied.clone().context("There is nothing to undo.")?;
    let mut next = tips.clone();
    next.let_go(now());
    let from = clients(h)
        .iter()
        .find(|client| client.uuid == applied.device)
        .and_then(own_limit);
    if from.as_ref().and_then(tips::kbps) != Some(applied.set_kbps) {
        commit(h, &mut tips, next, None)?;
        bail!(CHANGED);
    }
    let limit = Limit {
        device: applied.device,
        from,
        to: applied.previous,
    };
    commit(h, &mut tips, next, Some(limit))?;
    Ok(look(h, &mut tips))
}

/// Makes `next` the tips and saves `limit` with them: both or neither.
fn commit(h: &Host, tips: &mut Tips, next: Tips, limit: Option<Limit>) -> Result<()> {
    let path = &h.stream_tips.path;
    save(path, &next)?;
    if let Some(limit) = limit
        && let Err(error) = save_limit(h, limit)
    {
        save_or_warn(path, tips);
        return Err(error);
    }
    *tips = next;
    Ok(())
}

/// Saves the device as its page in the console does.
fn save_limit(h: &Host, limit: Limit) -> Result<()> {
    {
        let mut state = h.paired.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = state.clone();
        let client = next
            .clients
            .iter_mut()
            .find(|client| client.uuid == limit.device)
            .context("This device is no longer paired.")?;
        ensure!(own_limit(client) == limit.from, CHANGED);
        device_overrides::set_client_config_override(
            client,
            SETTING,
            limit.to.unwrap_or(Value::Null),
        )?;
        next.save(&h.paired_path)
            .context("The device's settings could not be saved. Nothing was changed.")?;
        *state = next;
    }
    h.notify_webrtc_clients_changed();
    tracing::info!("a device's bitrate limit was set or taken back on a stream tip");
    Ok(())
}

#[cfg(test)]
mod tests;
