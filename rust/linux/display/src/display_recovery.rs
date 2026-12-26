//! What a stream changed of the displays, on disk until it is undone, so that a host that dies
//! leaves nothing behind: the next start, or the process watching this one, puts it back.
use crate::{display::Snapshot, lock_unpoisoned};
use anyhow::{Context, Result};
use butterpollo_media_policy::topology::Position;
use rubylight_linux_desktop::{Change, Head, Mode};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Clone, Copy)]
pub struct RecoveryHooks {
    pub limiter: fn(&Path) -> Result<()>,
    pub audio: fn(&Path) -> Result<()>,
    pub microphone: fn(&Path) -> Result<()>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
struct Settings {
    name: String,
    mode: Option<(u32, u32, u32)>,
    scale: f64,
    transform: u32,
    hdr: Option<bool>,
}
impl Settings {
    fn of(head: &Head) -> Self {
        Self {
            name: head.name.clone(),
            mode: head
                .mode
                .map(|mode| (mode.width, mode.height, mode.refresh_mhz)),
            scale: head.scale,
            transform: head.transform,
            hdr: head.hdr,
        }
    }
    fn change(&self) -> Change {
        Change {
            mode: self.mode.map(|(width, height, refresh_mhz)| Mode {
                width,
                height,
                refresh_mhz,
            }),
            scale: (self.scale > 0.).then_some(self.scale),
            transform: Some(self.transform),
            hdr: self.hdr,
            ..Change::of(&self.name)
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Journal {
    /// The layout from before the first stream.
    layout: Option<Snapshot>,
    /// Displays that were off until a stream switched them on, by device id.
    switched_on: BTreeSet<String>,
    /// Displays' own settings, by device id.
    displays: BTreeMap<String, Settings>,
    /// Where displays moved for remote monitors belong.
    positions: BTreeMap<String, Position>,
    limiter: bool,
    audio: bool,
    microphone: bool,
}
impl Journal {
    fn is_empty(&self) -> bool {
        self.layout.is_none()
            && self.switched_on.is_empty()
            && self.displays.is_empty()
            && self.positions.is_empty()
            && !(self.limiter || self.audio || self.microphone)
    }
}
#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    /// This process' own changes.
    live: Journal,
    /// What an earlier process left and could not be undone yet.
    left: Journal,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);
static HOOKS: Mutex<Option<RecoveryHooks>> = Mutex::new(None);

fn with<R>(change: impl FnOnce(&mut State) -> R) -> R {
    change(lock_unpoisoned(&STATE).get_or_insert_default())
}
fn save(state: &State) -> Result<()> {
    let Some(path) = &state.path else {
        return Ok(());
    };
    if state.live.is_empty() && state.left.is_empty() {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error).context("removing the display recovery journal")
            }
            _ => Ok(()),
        };
    }
    // What the earlier process found is older than what this one did.
    let mut merged = state.live.clone();
    merged.displays.extend(state.left.displays.clone());
    merged.positions.extend(state.left.positions.clone());
    merged.layout = state.left.layout.clone().or(merged.layout);
    merged.switched_on.extend(state.left.switched_on.clone());
    merged.limiter |= state.left.limiter;
    merged.audio |= state.left.audio;
    merged.microphone |= state.left.microphone;
    butterpollo_session::state::atomic_write(path, &serde_json::to_vec_pretty(&merged)?)
        .context("writing the display recovery journal")
}
fn update(change: impl FnOnce(&mut State)) -> Result<()> {
    with(|state| {
        change(state);
        save(state)
    })
}
fn undo(left: &mut Journal, directory: &Path, hooks: Option<RecoveryHooks>) -> Result<()> {
    let mut failed = None;
    let mut keep = |what: &str, result: Result<()>| match result {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(what, error = %format!("{error:#}"), "an interrupted stream's change could not be undone yet");
            failed.get_or_insert(error);
            false
        }
    };
    // Game Mode has none of a desktop's displays: their settings wait for the desktop.
    let desktop = !rubylight_linux_desktop::game_mode::active();
    if desktop && (left.layout.is_some() || !left.switched_on.is_empty()) {
        // A layout knows only the displays that were on, or has one that a stream switched on.
        let before = left.layout.clone().map_or_else(Snapshot::capture, Ok);
        if keep(
            "layout",
            before.and_then(|layout| layout.restore_without(&left.switched_on)),
        ) {
            left.layout = None;
            left.switched_on.clear();
        }
    }
    left.displays.retain(|_, settings| {
        !desktop
            || !keep(
                "display settings",
                rubylight_linux_desktop::apply(&[settings.change()]),
            )
    });
    if desktop && !left.positions.is_empty() {
        let result = crate::display::Topology::query()
            .and_then(|mut topology| topology.set_positions(&left.positions));
        if keep("display positions", result) {
            left.positions.clear();
        }
    }
    if let Some(hooks) = hooks {
        for (flag, what, hook) in [
            (&mut left.limiter, "frame limiter", hooks.limiter),
            (&mut left.audio, "audio", hooks.audio),
            (&mut left.microphone, "microphone", hooks.microphone),
        ] {
            if *flag && keep(what, hook(directory)) {
                *flag = false;
            }
        }
    }
    failed.map_or(Ok(()), Err)
}
/// Takes the journal and undoes what an interrupted host left behind. What could not be is
/// returned for the log, and kept for [`recover_pending`].
pub fn initialize_with(directory: &Path, hooks: RecoveryHooks) -> Result<Option<anyhow::Error>> {
    *lock_unpoisoned(&HOOKS) = Some(hooks);
    let path = directory.join("display-recovery.json");
    let mut trouble = None;
    let mut left = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            let aside = path.with_extension("corrupt.json");
            let _ = std::fs::rename(&path, aside);
            trouble = Some(
                anyhow::Error::from(error).context("the display recovery journal is unreadable"),
            );
            Journal::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Journal::default(),
        Err(error) => return Err(error).context("reading the display recovery journal"),
    };
    if !left.is_empty()
        && let Err(error) = undo(&mut left, directory, Some(hooks))
    {
        trouble = Some(error);
    }
    with(|state| {
        state.path = Some(path);
        state.left = left;
        save(state)
    })?;
    Ok(trouble)
}
/// Whether this session can still undo something an earlier host left.
pub fn has_pending() -> bool {
    with(|state| {
        let left = &state.left;
        if rubylight_linux_desktop::game_mode::active() {
            left.limiter || left.audio || left.microphone
        } else {
            !left.is_empty()
        }
    })
}
/// Tries again to undo what an earlier host left. `Ok(true)` when nothing is left any more.
pub fn recover_pending() -> Result<bool> {
    let (mut left, directory) = with(|state| {
        let directory = state.path.as_ref().and_then(|path| path.parent());
        (state.left.clone(), directory.map(Path::to_path_buf))
    });
    if left.is_empty() {
        return Ok(false);
    }
    let hooks = *lock_unpoisoned(&HOOKS);
    let result = undo(&mut left, &directory.unwrap_or_default(), hooks);
    let done = left.is_empty();
    update(|state| state.left = left)?;
    result?;
    Ok(done)
}
/// Waits for the host `pid` to end, then undoes what it left.
pub fn wait_and_recover_with(pid: u32, directory: &Path, hooks: RecoveryHooks) -> Result<()> {
    // SAFETY: the pidfd is closed below; poll gets one live descriptor.
    unsafe {
        let handle = libc::syscall(libc::SYS_pidfd_open, pid, 0) as i32;
        if handle >= 0 {
            let mut wait = libc::pollfd {
                fd: handle,
                events: libc::POLLIN,
                revents: 0,
            };
            while libc::poll(&mut wait, 1, -1) < 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
            }
            libc::close(handle);
        }
    }
    initialize_with(directory, hooks)?.map_or(Ok(()), Err)
}
pub fn reset() -> Result<()> {
    update(|state| {
        state.live = Journal::default();
        state.left = Journal::default();
    })
}
/// The layout to go back to while a stream arranges the displays; `None` once it is back.
pub(crate) fn layout(before: Option<Snapshot>) -> Result<()> {
    update(|state| {
        // The one from before a stream switched its display on is older than what it arranges.
        state.live.layout = before.map(|before| state.live.layout.take().unwrap_or(before));
    })
}
/// A stream is about to switch the display `id` on, over the layout `before`.
pub(crate) fn switching_on(id: &str, before: Snapshot) -> Result<()> {
    update(|state| {
        state.live.switched_on.insert(id.to_owned());
        state.live.layout.get_or_insert(before);
    })
}
/// The display `id` is off again.
pub(crate) fn switched_off(id: &str) -> Result<()> {
    update(|state| {
        state.live.switched_on.remove(id);
    })
}
/// The layout an earlier host could not restore: a stream goes back to that one, not to what
/// it finds.
pub(crate) fn take_left_layout() -> Option<Snapshot> {
    with(|state| state.left.layout.take())
}
pub(crate) fn display_changing(id: &str, before: &Head) -> Result<()> {
    update(|state| {
        state
            .live
            .displays
            .entry(id.to_owned())
            .or_insert_with(|| Settings::of(before));
    })
}
pub fn release(id: &str) -> Result<()> {
    update(|state| {
        state.live.displays.remove(id);
    })
}
pub fn position(id: &str, _output: &str, before: Position, _applied: Position) -> Result<()> {
    update(|state| {
        state.live.positions.insert(id.to_owned(), before);
    })
}
pub fn release_position(id: &str) -> Result<()> {
    update(|state| {
        state.live.positions.remove(id);
    })
}
/// The frame limiter has settings to give back.
pub fn external(pending: bool) -> Result<()> {
    update(|state| state.live.limiter = pending)
}
pub fn audio(pending: bool) -> Result<()> {
    update(|state| state.live.audio = pending)
}
pub fn microphone(pending: bool) -> Result<()> {
    update(|state| state.live.microphone = pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests share this process' journal.
    static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn a_display_only_the_stream_switched_on_goes_off_after_a_crash() {
        let _one = lock_unpoisoned(&ONE);
        let node = |id: &str, x: i32, active: bool| {
            serde_json::json!({
                "id": id, "label": id, "kind": "physical", "active": active, "primary": x == 0,
                "desired_position": {"x": x, "y": 0}, "device_id": id,
                "mode": {"width": 1920, "height": 1080, "refresh_hz": 60.0},
            })
        };
        let snapshot = |nodes: &[serde_json::Value]| {
            Snapshot::decode(&serde_json::json!({"version": 1, "nodes": nodes, "hdr": {}})).unwrap()
        };
        // A stream of the display that is off: it goes on, and then the streams lay both out.
        let now = [node("off", 0, true), node("on", 1920, true)];
        switching_on("off", snapshot(&[node("on", 0, true)])).unwrap();
        layout(Some(snapshot(&now))).unwrap();
        // All that a host that dies leaves is its journal.
        let left = with(|state| serde_json::to_vec(&state.live).unwrap());
        reset().unwrap();
        let left: Journal = serde_json::from_slice(&left).unwrap();
        assert!(!left.is_empty());
        for before in [left.layout.unwrap(), snapshot(&now)] {
            let plan = before.plan(snapshot(&now).nodes, &[], &left.switched_on);
            let on: Vec<_> = plan.iter().filter(|node| node.active).collect();
            assert_eq!(on.len(), 1);
            assert_eq!(on[0].device_id, "on");
        }
        // The stream that ends as it should leaves nothing.
        switching_on("off", snapshot(&[node("on", 0, true)])).unwrap();
        switched_off("off").unwrap();
        layout(None).unwrap();
        assert!(with(|state| state.live.is_empty()));
    }
    #[test]
    fn an_interrupted_streams_flags_are_undone_once() {
        let _one = lock_unpoisoned(&ONE);
        use std::sync::atomic::{AtomicUsize, Ordering};
        static AUDIO: AtomicUsize = AtomicUsize::new(0);
        let hooks = RecoveryHooks {
            limiter: |_| Ok(()),
            audio: |_| {
                AUDIO.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            microphone: |_| anyhow::bail!("not yet"),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display-recovery.json");
        std::fs::write(&path, r#"{"audio":true,"microphone":true}"#).unwrap();
        assert!(initialize_with(dir.path(), hooks).unwrap().is_some());
        assert_eq!(AUDIO.load(Ordering::Relaxed), 1);
        assert!(has_pending());
        let kept: Journal = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(kept.microphone && !kept.audio);
        reset().unwrap();
        assert!(!path.exists());
        std::fs::write(&path, "{").unwrap();
        assert!(initialize_with(dir.path(), hooks).unwrap().is_some());
        assert!(dir.path().join("display-recovery.corrupt.json").exists());
        assert!(!has_pending());
    }
}
