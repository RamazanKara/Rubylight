//! What Rubylight changes in Windows for Work, and the way back.
//!
//! Each change is noted on disk before it is made, so that a crash, an update or a restart loses
//! none. Turning Work off puts each one back, once, and the uninstaller does the same. A switch that
//! already stood as Work needs it is somebody else's and never noted. One that has changed since, or
//! that somebody needs by now, is left alone.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The note's name in the host's folder. It stands there as long as something may be ours.
pub const NOTE: &str = "work-windows-changes.json";
const MAX_NOTE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    /// Windows may open a second session beside the person's own.
    ChildSessions,
    /// Windows' own switch for Remote Desktop, and nothing else of it.
    RemoteDesktop,
    ClipboardHistory,
    ClipboardSync,
}

impl Switch {
    /// How it has to stand for Work, as Windows keeps it. Remote Desktop's is "refuse connections".
    pub fn wanted(self) -> u32 {
        u32::from(self == Self::ChildSessions)
    }
    fn name(self) -> &'static str {
        match self {
            Self::ChildSessions => "child sessions",
            Self::RemoteDesktop => "Remote Desktop",
            Self::ClipboardHistory => "clipboard history",
            Self::ClipboardSync => "clipboard sync",
        }
    }

    /// Each Windows account has its own.
    fn is_personal(self) -> bool {
        matches!(self, Self::ClipboardHistory | Self::ClipboardSync)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// `None`: Windows has no value, and goes by its own default.
    At(Option<u32>),
    /// It belongs to an account that is not signed in at the PC.
    Away,
}

/// The switches of this PC. Every write is on the disk before it returns.
pub trait Windows {
    /// Production reads through a pinned, checked handle. Only a missing file is empty.
    fn open_note(&self, path: &Path) -> io::Result<Option<File>> {
        match File::open(path) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands>;
    fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()>;
    /// Whether a note names a possible user of this PC.
    fn valid_account(&self, account: &str) -> bool {
        !account.trim().is_empty()
    }
    /// The account of the person at the PC.
    fn account(&self) -> io::Result<String>;
    /// Whether the firewall lets other PCs reach Remote Desktop. `None`: nobody knows.
    fn reachable(&self) -> Option<bool>;
    /// Whether somebody besides Work has a session open that hangs on `switch`.
    fn in_use(&self, switch: Switch) -> io::Result<bool>;
}

impl<W: Windows + ?Sized> Windows for Box<W> {
    fn open_note(&self, path: &Path) -> io::Result<Option<File>> {
        (**self).open_note(path)
    }
    fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands> {
        (**self).stands(switch, account)
    }
    fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()> {
        (**self).set(switch, account, value)
    }
    fn valid_account(&self, account: &str) -> bool {
        (**self).valid_account(account)
    }
    fn account(&self) -> io::Result<String> {
        (**self).account()
    }
    fn reachable(&self) -> Option<bool> {
        (**self).reachable()
    }
    fn in_use(&self, switch: Switch) -> io::Result<bool> {
        (**self).in_use(switch)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Change {
    switch: Switch,
    // A missing value is written as JSON null. An absent field is damage.
    #[serde(deserialize_with = "Option::deserialize")]
    before: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    /// [`Windows::reachable`] as it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reachable: Option<bool>,
}

impl Change {
    fn validate(&self, windows: &impl Windows) -> io::Result<()> {
        let account_ok = match self.account.as_deref() {
            Some(id) => self.switch.is_personal() && windows.valid_account(id),
            None => !self.switch.is_personal(),
        };
        if !account_ok
            || self
                .before
                .is_some_and(|v| v > 1 || v == self.switch.wanted())
            || (self.switch == Switch::ChildSessions && self.before.is_none())
            || (self.switch != Switch::RemoteDesktop && self.reachable.is_some())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

/// Keep a newer switch byte for byte. A malformed entry for a known switch must
/// never be mistaken for a newer one.
#[derive(Serialize, Deserialize)]
#[serde(untagged, try_from = "Box<RawValue>")]
enum Entry {
    Known(Change),
    Newer(Box<RawValue>),
}

impl TryFrom<Box<RawValue>> for Entry {
    type Error = io::Error;

    fn try_from(raw: Box<RawValue>) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct Name<'a> {
            switch: &'a str,
        }
        let name = serde_json::from_str::<Name>(raw.get())?.switch;
        if name.trim().is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if Switch::deserialize(
            serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name),
        )
        .is_err()
        {
            return Ok(Self::Newer(raw));
        }
        Ok(Self::Known(serde_json::from_str(raw.get())?))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Note {
    /// Work is being turned off. An unfinished setup may also have made changes.
    /// Only saving Work as on again cancels a pending restore.
    #[serde(default)]
    undo: bool,
    changes: Vec<Entry>,
}

impl Note {
    fn known(&self) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter_map(|entry| match entry {
            Entry::Known(change) => Some(change),
            Entry::Newer(_) => None,
        })
    }

    fn has_newer(&self) -> bool {
        self.changes.iter().any(|e| matches!(e, Entry::Newer(_)))
    }

    fn forget(&mut self, switch: Switch, account: Option<&str>) {
        self.changes.retain(|entry| match entry {
            Entry::Known(c) => c.switch != switch || c.account.as_deref() != account,
            Entry::Newer(_) => true,
        });
    }
}

pub struct Changes<W> {
    windows: W,
    note: PathBuf,
    firewall_unknown: std::cell::Cell<bool>,
}

impl<W: Windows> Changes<W> {
    /// `directory` is the host's own. Only one at a time may change or put back.
    pub fn new(windows: W, directory: &Path) -> Self {
        Self {
            windows,
            note: directory.join(NOTE),
            firewall_unknown: std::cell::Cell::new(false),
        }
    }

    fn read(&self) -> io::Result<Note> {
        let Some(file) = self.windows.open_note(&self.note)? else {
            return Ok(Note::default());
        };
        let mut bytes = Vec::new();
        file.take(MAX_NOTE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_NOTE_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let note: Note = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let mut seen = std::collections::HashSet::new();
        for change in note.known() {
            change.validate(&self.windows)?;
            if !seen.insert((change.switch, &change.account)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(note)
    }

    fn write(&self, note: &Note) -> io::Result<()> {
        if note.changes.is_empty() {
            return match std::fs::remove_file(&self.note) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec(note)?;
        if bytes.len() > MAX_NOTE_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        crate::state::atomic_write(&self.note, &bytes).map_err(io::Error::other)
    }

    /// The switches that are noted as changed for Work.
    pub fn made(&self) -> io::Result<Vec<Switch>> {
        let note = self.read()?;
        if note.has_newer() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut made = Vec::new();
        for change in note.known() {
            if !made.contains(&change.switch) {
                made.push(change.switch);
            }
        }
        Ok(made)
    }

    /// Sets `switches` as Work needs them, after somebody said yes to exactly these. The answer
    /// leaves out what stood right already.
    pub fn make(&self, switches: &[Switch]) -> io::Result<Vec<Switch>> {
        let mut note = self.read()?;
        let mut changed = Vec::new();
        for &switch in switches {
            let account = if switch.is_personal() {
                Some(self.windows.account()?)
            } else {
                None
            };
            let wanted = Some(switch.wanted());
            let before = match self.windows.stands(switch, account.as_deref())? {
                Stands::At(value) if value == wanted => continue,
                Stands::At(value) => value,
                Stands::Away => return Err(io::Error::other("nobody is signed in at the PC")),
            };
            // Somebody switched it back since an earlier yes, and that is how it stood before.
            note.forget(switch, account.as_deref());
            let change = Change {
                switch,
                before,
                account: account.clone(),
                reachable: (switch == Switch::RemoteDesktop)
                    .then(|| self.windows.reachable())
                    .flatten(),
            };
            change.validate(&self.windows)?;
            note.changes.push(Entry::Known(change));
            self.write(&note)?;
            let set = self.windows.set(switch, account.as_deref(), wanted);
            let now = self.windows.stands(switch, account.as_deref());
            if set.is_err() || !matches!(now, Ok(Stands::At(value)) if value == wanted) {
                // A flush can fail after Windows has changed, and the account may
                // have left between writing and checking. Only a confirmed original
                // value means this press cannot have left anything to undo.
                if matches!(now, Ok(Stands::At(value)) if value == before) {
                    note.changes.pop();
                    self.write(&note)?;
                }
                set?;
                now?;
                return Err(io::Error::other("the switch did not keep its value"));
            }
            tracing::info!(?switch, ?before, "changed in Windows for Work");
            changed.push(switch);
        }
        Ok(changed)
    }

    /// Before Work is saved as off, or with `false` if that failed. A host that ends in between
    /// finds it here, and [`recover`](Self::recover) knows what became of it.
    pub fn undo_once_off(&self, undo: bool) -> io::Result<()> {
        let mut note = self.read()?;
        if note.changes.is_empty() || note.undo == undo {
            return Ok(());
        }
        note.undo = undo;
        self.write(&note)
    }

    /// Once when the host starts. What does not stand as it was left is no longer ours, also if
    /// somebody sets it the same way later.
    pub fn recover(&self, work_is_on: bool) -> io::Result<()> {
        let mut note = self.read()?;
        let (undo, count) = (note.undo, note.changes.len());
        note.undo &= !work_is_on;
        let mut failed = None;
        note.changes.retain(|entry| {
            let Entry::Known(change) = entry else {
                return true;
            };
            match self
                .windows
                .stands(change.switch, change.account.as_deref())
            {
                Ok(Stands::At(value)) => value == Some(change.switch.wanted()),
                Ok(Stands::Away) => true,
                Err(error) => {
                    failed.get_or_insert(error);
                    true
                }
            }
        });
        if count != note.changes.len() || undo != note.undo {
            self.write(&note)?;
        }
        failed.map_or(Ok(()), Err)
    }

    /// With Work off and its session gone: each change goes back once, if it is still as it was left
    /// and nobody else needs it. Another account's settings wait until it is signed in.
    pub fn put_back(&self) -> io::Result<bool> {
        let note = self.read()?;
        if !note.undo {
            return Ok(true);
        }
        self.restore(note, false)
    }

    /// Uninstall cannot wait for another start, even if the disk is full.
    pub fn uninstall(&self) -> io::Result<()> {
        let mut note = self.read()?;
        note.undo = true;
        self.restore(note, true).map(|_| ())
    }

    /// Remote Desktop stayed on because the firewall could not be compared.
    pub fn firewall_unknown(&self) -> bool {
        self.firewall_unknown.get()
    }

    fn restore(&self, mut note: Note, uninstall: bool) -> io::Result<bool> {
        let mut away = false;
        self.firewall_unknown.set(false);
        let mut failed = Vec::new();
        if note.has_newer() {
            failed.push("settings from a newer version");
        }
        for change in note.known().cloned().collect::<Vec<_>>() {
            let result = match self.put_one_back(&change, uninstall, &mut failed) {
                Ok(false) => {
                    away = true;
                    if uninstall && !failed.contains(&change.switch.name()) {
                        failed.push(change.switch.name());
                    }
                    continue;
                }
                Ok(true) => {
                    note.forget(change.switch, change.account.as_deref());
                    self.write(&note)
                }
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                tracing::warn!(?change.switch, %error, "could not finish restoring a Windows setting");
                if !failed.contains(&change.switch.name()) {
                    failed.push(change.switch.name());
                }
            }
        }
        if !failed.is_empty() {
            if uninstall
                && self.firewall_unknown()
                && !failed.contains(&Switch::RemoteDesktop.name())
            {
                failed.push(Switch::RemoteDesktop.name());
            }
            let mut reason = failed.join(", ");
            if uninstall && away {
                reason.push_str(". The clipboard settings belong to another Windows account. Ask that person to sign in first");
            }
            return Err(io::Error::other(reason));
        }
        Ok(note.changes.is_empty())
    }

    /// Whether `change` is over, one way or the other.
    fn put_one_back(
        &self,
        change: &Change,
        uninstall: bool,
        failed: &mut Vec<&'static str>,
    ) -> io::Result<bool> {
        let &Change {
            switch,
            before,
            ref account,
            reachable,
        } = change;
        let account = account.as_deref();
        match self.windows.stands(switch, account)? {
            Stands::Away => return Ok(false),
            Stands::At(value) if value != Some(switch.wanted()) => {
                tracing::info!(?switch, "changed by somebody since Work did, so it stays");
                return Ok(true);
            }
            Stands::At(_) => {}
        }
        // A firewall that was opened since then was opened for somebody.
        let now = (switch == Switch::RemoteDesktop)
            .then(|| self.windows.reachable())
            .flatten();
        if switch == Switch::RemoteDesktop && (reachable.is_none() || now.is_none()) {
            // We cannot establish whether somebody opened it in the meantime.
            // Hand it over permanently, just as for a known new exception.
            self.firewall_unknown.set(true);
            return Ok(true);
        }
        let opened = reachable == Some(false) && now == Some(true);
        if opened || self.windows.in_use(switch)? {
            tracing::info!(
                ?switch,
                opened,
                "somebody needs what Work changed, so it stays"
            );
            // Off hands the setting over. Uninstall must name every switch it
            // leaves enabled, even when the owner process is already gone.
            if uninstall {
                if !opened {
                    return Err(io::Error::other("still in use"));
                }
                // A new firewall exception is a permanent handover, even
                // if the uninstaller is run again after other users leave.
                failed.push(switch.name());
            }
            return Ok(true);
        }
        self.windows.set(switch, account, before)?;
        tracing::info!(?switch, ?before, "put back in Windows, as Work is off");
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Switch::*;
    use std::cell::{Cell, RefCell};

    const ALL: [Switch; 4] = [
        ChildSessions,
        RemoteDesktop,
        ClipboardHistory,
        ClipboardSync,
    ];
    type Key = (Switch, Option<String>);

    /// A PC as Windows is out of the box, with one person who keeps a clipboard history.
    struct Pc {
        folder: tempfile::TempDir,
        switches: RefCell<Vec<(Key, u32)>>,
        person: RefCell<Option<&'static str>>,
        reachable: Cell<Option<bool>>,
        in_use: RefCell<Vec<Switch>>,
        /// Windows refuses to write this one, or the host ends right before it.
        stuck: Cell<Option<Switch>>,
        writes: Cell<u32>,
        lose_note: Cell<bool>,
        ignored: Cell<bool>,
        flush_fails: Cell<bool>,
        verify_fails: Cell<bool>,
        leave_after_set: Cell<bool>,
    }

    impl Pc {
        fn new() -> Self {
            let own = |switch| ((switch, Some("ann".to_owned())), 1);
            Self {
                folder: tempfile::tempdir().unwrap(),
                switches: RefCell::new(vec![
                    ((ChildSessions, None), 0),
                    ((RemoteDesktop, None), 1),
                    own(ClipboardHistory),
                ]),
                person: RefCell::new(Some("ann")),
                reachable: Cell::new(Some(false)),
                in_use: RefCell::default(),
                stuck: Cell::new(None),
                writes: Cell::new(0),
                lose_note: Cell::new(false),
                ignored: Cell::new(false),
                flush_fails: Cell::new(false),
                verify_fails: Cell::new(false),
                leave_after_set: Cell::new(false),
            }
        }
        fn work(&self) -> Changes<&Self> {
            Changes::new(self, self.folder.path())
        }
        fn at(&self, switch: Switch) -> Option<u32> {
            let account = switch.is_personal().then(|| "ann".to_owned());
            self.value(&(switch, account))
        }
        fn value(&self, key: &Key) -> Option<u32> {
            let switches = self.switches.borrow();
            Some(switches.iter().find(|(other, _)| other == key)?.1)
        }
        fn put(&self, key: Key, value: Option<u32>) {
            let mut switches = self.switches.borrow_mut();
            switches.retain(|(other, _)| *other != key);
            switches.extend(value.map(|value| (key, value)));
        }
        fn all(&self) -> [Option<u32>; 4] {
            ALL.map(|switch| self.at(switch))
        }
        fn noted(&self) -> bool {
            self.folder.path().join(NOTE).exists()
        }
        fn turn_off(&self) -> io::Result<bool> {
            self.work().undo_once_off(true)?;
            self.work().put_back()
        }
    }

    impl Windows for &Pc {
        fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands> {
            if self.writes.get() > 0 && self.verify_fails.replace(false) {
                return Err(io::Error::other("could not verify the write"));
            }
            if account.is_some() && account != *self.person.borrow() {
                return Ok(Stands::Away);
            }
            Ok(Stands::At(
                self.value(&(switch, account.map(str::to_owned))),
            ))
        }
        fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()> {
            assert!(self.noted(), "{switch:?} was written before it was noted");
            if self.stuck.get() == Some(switch) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if self.ignored.get() {
                return Ok(());
            }
            if self.lose_note.replace(false) {
                let note = self.folder.path().join(NOTE);
                std::fs::remove_file(&note)?;
                std::fs::create_dir(note)?;
            }
            self.writes.set(self.writes.get() + 1);
            self.put((switch, account.map(str::to_owned)), value);
            if self.flush_fails.replace(false) {
                return Err(io::Error::other("the write succeeded but the flush failed"));
            }
            if self.leave_after_set.replace(false) {
                *self.person.borrow_mut() = None;
            }
            Ok(())
        }
        fn account(&self) -> io::Result<String> {
            let person = self.person.borrow();
            person
                .map(str::to_owned)
                .ok_or(io::ErrorKind::NotFound.into())
        }
        fn reachable(&self) -> Option<bool> {
            self.reachable.get()
        }
        fn in_use(&self, switch: Switch) -> io::Result<bool> {
            Ok(self.in_use.borrow().contains(&switch))
        }
    }

    const FOR_WORK: [Option<u32>; 4] = [Some(1), Some(0), Some(0), Some(0)];

    #[test]
    fn everything_goes_back_as_it_was_when_work_is_turned_off_and_only_once() {
        let pc = Pc::new();
        let before = pc.all();
        pc.work().make(&ALL).unwrap();
        assert_eq!(pc.all(), FOR_WORK);
        assert_eq!(pc.work().made().unwrap(), ALL);
        // Work stays on over a restart, an update and a new sign-in.
        pc.work().recover(true).unwrap();
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.all(), FOR_WORK);

        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), before, "also the value that was not there");
        assert!(!pc.noted());
        // The person turns Remote Desktop on themselves, and Work goes on and off again.
        pc.put((RemoteDesktop, None), Some(0));
        let writes = pc.writes.get();
        assert!(pc.turn_off().unwrap());
        assert_eq!((pc.at(RemoteDesktop), pc.writes.get()), (Some(0), writes));
    }

    #[test]
    fn only_what_the_yes_was_for_is_changed() {
        let pc = Pc::new();
        pc.work().make(&[RemoteDesktop]).unwrap();
        assert_eq!(pc.all(), [Some(0), Some(0), Some(1), None]);
        assert_eq!(pc.work().made().unwrap(), [RemoteDesktop]);
    }

    #[test]
    fn a_switch_that_stood_right_already_is_somebody_elses() {
        let pc = Pc::new();
        pc.put((RemoteDesktop, None), Some(0));
        pc.put((ChildSessions, None), Some(1));
        let changed = pc.work().make(&ALL).unwrap();
        assert_eq!(changed, [ClipboardHistory, ClipboardSync]);
        assert_eq!(pc.work().made().unwrap(), changed);
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), [Some(1), Some(0), Some(1), None]);
    }

    #[test]
    fn what_changed_since_is_left_alone() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.put((ClipboardHistory, Some("ann".into())), Some(1));
        pc.put((RemoteDesktop, None), None);
        pc.work().recover(true).unwrap();
        assert_eq!(pc.work().made().unwrap(), [ChildSessions, ClipboardSync]);
        // Set the same way later, but by the person: not ours any more.
        pc.put((RemoteDesktop, None), Some(0));
        pc.put((ChildSessions, None), Some(0));
        // Since the last start, and to something else than it was before Work.
        pc.put((ClipboardSync, Some("ann".into())), Some(1));
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), [Some(0), Some(0), Some(1), Some(1)]);
    }

    #[test]
    fn uninstall_does_not_silently_leave_rdp_enabled_when_in_use() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.in_use
            .borrow_mut()
            .extend([ChildSessions, RemoteDesktop]);
        let left = pc.work().uninstall().unwrap_err().to_string();
        for switch in [ChildSessions, RemoteDesktop] {
            assert!(left.contains(switch.name()), "{left}");
        }
        assert!(pc.noted());
        assert_eq!(pc.all(), [Some(1), Some(0), Some(1), None]);
        pc.in_use.borrow_mut().clear();
        pc.work().uninstall().unwrap();
        assert!(!pc.noted());
        assert_eq!(pc.all(), [Some(0), Some(1), Some(1), None]);
    }

    #[test]
    fn uninstall_names_a_firewall_handover_even_beside_a_busy_child() {
        for now in [Some(true), None] {
            let pc = Pc::new();
            pc.work().make(&[RemoteDesktop, ChildSessions]).unwrap();
            pc.in_use.borrow_mut().push(ChildSessions);
            pc.reachable.set(now);
            let left = pc.work().uninstall().unwrap_err().to_string();
            assert!(left.contains(ChildSessions.name()) && left.contains(RemoteDesktop.name()));
            pc.in_use.borrow_mut().clear();
            pc.reachable.set(Some(false));
            pc.work().uninstall().unwrap();
            assert_eq!(pc.at(RemoteDesktop), Some(0));
            assert!(!pc.noted());
        }
    }

    #[test]
    fn remote_desktop_that_somebody_needs_stays_on() {
        // Used from outside, or by another program.
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.in_use.borrow_mut().push(RemoteDesktop);
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), [Some(0), Some(0), Some(1), None]);
        assert!(!pc.noted(), "asked once");

        // The firewall was opened for it since: somebody set it up.
        let pc = Pc::new();
        pc.work().make(&[RemoteDesktop]).unwrap();
        pc.reachable.set(Some(true));
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.at(RemoteDesktop), Some(0));

        // A known exception that has not changed still belongs to the old setup.
        let pc = Pc::new();
        pc.reachable.set(Some(true));
        pc.work().make(&[RemoteDesktop]).unwrap();
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.at(RemoteDesktop), Some(1));
    }

    #[test]
    fn an_unknown_firewall_leaves_remote_desktop_on_and_tells_the_owner() {
        for (then, now) in [
            (Some(false), None),
            (Some(true), None),
            (None, Some(true)),
            (None, Some(false)),
            (None, None),
        ] {
            for uninstall in [false, true] {
                let pc = Pc::new();
                pc.reachable.set(then);
                pc.work().make(&[RemoteDesktop, ChildSessions]).unwrap();
                pc.reachable.set(now);
                let work = pc.work();
                if uninstall {
                    work.uninstall().unwrap();
                } else {
                    work.undo_once_off(true).unwrap();
                    assert!(work.put_back().unwrap());
                }
                assert_eq!(pc.at(RemoteDesktop), Some(0), "{then:?} {now:?}");
                assert!(work.firewall_unknown());
                assert_eq!(pc.at(ChildSessions), Some(0));
                assert!(!pc.noted(), "a later retry must not turn it off");
            }
        }
    }

    #[test]
    fn a_second_session_that_another_program_has_open_stays_allowed() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.in_use.borrow_mut().push(ChildSessions);
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), [Some(1), Some(1), Some(1), None]);
    }

    #[test]
    fn a_host_that_ends_while_it_changes_something_leaves_nothing_behind() {
        for last in ALL {
            let pc = Pc::new();
            let before = pc.all();
            pc.stuck.set(Some(last));
            pc.work().make(&ALL).unwrap_err();
            pc.stuck.set(None);
            pc.work().recover(false).unwrap();
            assert!(
                !pc.work().made().unwrap().contains(&last),
                "it never changed"
            );
            assert!(pc.turn_off().unwrap());
            assert_eq!(pc.all(), before, "{last:?}");
        }
    }

    #[test]
    fn a_host_that_ends_while_work_is_turned_off_goes_on_with_it() {
        for last in ALL {
            let pc = Pc::new();
            let before = pc.all();
            pc.work().make(&ALL).unwrap();
            pc.stuck.set(Some(last));
            pc.turn_off().unwrap_err();
            assert!(pc.noted());
            pc.stuck.set(None);
            pc.work().recover(false).unwrap();
            assert!(pc.work().put_back().unwrap());
            assert_eq!(pc.all(), before, "{last:?}");
        }
        // It ended before Work was saved as off, so Work is on and keeps what it needs.
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.work().undo_once_off(true).unwrap();
        pc.work().recover(true).unwrap();
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.all(), FOR_WORK);
    }

    #[test]
    fn an_unfinished_setup_keeps_its_changes_after_a_restart() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        // Work is not on yet, and the host starts anew.
        pc.work().recover(false).unwrap();
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.all(), FOR_WORK);
    }

    #[test]
    fn one_switch_that_windows_refuses_holds_up_no_other_and_is_tried_again() {
        let pc = Pc::new();
        let before = pc.all();
        pc.work().make(&ALL).unwrap();
        pc.stuck.set(Some(ChildSessions));
        pc.turn_off().unwrap_err();
        assert_eq!(pc.work().made().unwrap(), [ChildSessions]);
        pc.stuck.set(None);
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.all(), before);
    }

    #[test]
    fn a_clipboard_goes_back_to_the_account_it_was_changed_for() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        *pc.person.borrow_mut() = Some("ben");
        pc.put((ClipboardHistory, Some("ben".into())), Some(0));
        pc.work().recover(true).unwrap();
        assert!(!pc.turn_off().unwrap(), "it waits for its person");
        assert_eq!(pc.at(ClipboardHistory), Some(0));
        assert_eq!(pc.value(&(ClipboardHistory, Some("ben".into()))), Some(0));
        *pc.person.borrow_mut() = Some("ann");
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.at(ClipboardHistory), Some(1));
        assert!(!pc.noted());
    }

    #[test]
    fn damaged_or_unreadable_notes_are_never_empty_or_overwritten() {
        let pc = Pc::new();
        let path = pc.folder.path().join(NOTE);
        std::fs::write(&path, "{").unwrap();
        assert!(pc.turn_off().is_err());
        assert!(pc.work().make(&ALL).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(pc.work().recover(false).is_err());
        assert!(pc.turn_off().is_err());
        assert_eq!(pc.writes.get(), 0);
    }

    #[test]
    fn no_part_of_an_invalid_note_can_change_windows() {
        for entry in [
            r#"{"switch":"remote_desktop","before":12}"#,
            r#"{"switch":"remote_desktop","before":1,"account":"ann"}"#,
            r#"{"switch":"clipboard_history","before":1}"#,
            r#"{"switch":"clipboard_sync","account":"","before":1}"#,
            r#"{"switch":"clipboard_sync","account":"ann"}"#,
            r#"{"switch":"child_sessions","before":0}"#,
        ] {
            let pc = Pc::new();
            pc.put((ChildSessions, None), Some(1));
            let note = format!(
                r#"{{"undo":true,"changes":[{{"switch":"child_sessions","before":0}},{entry}]}}"#
            );
            std::fs::write(pc.folder.path().join(NOTE), &note).unwrap();
            assert!(pc.work().put_back().is_err(), "{entry}");
            assert_eq!(pc.writes.get(), 0);
        }
    }

    #[test]
    fn a_write_that_may_have_taken_effect_stays_noted_until_restored() {
        for (switch, flush, read, away) in [
            (RemoteDesktop, true, false, false),
            (RemoteDesktop, false, true, false),
            (ClipboardHistory, false, false, true),
        ] {
            let pc = Pc::new();
            let before = pc.at(switch);
            pc.flush_fails.set(flush);
            pc.verify_fails.set(read);
            pc.leave_after_set.set(away);
            pc.work().make(&[switch]).unwrap_err();
            assert_ne!(pc.at(switch), before);
            assert_eq!(pc.work().made().unwrap(), [switch]);
            *pc.person.borrow_mut() = Some("ann");
            assert!(pc.turn_off().unwrap());
            assert_eq!(pc.at(switch), before);
        }
    }

    #[test]
    fn a_new_change_alone_does_not_cancel_an_earlier_pending_restore() {
        let pc = Pc::new();
        pc.work().make(&[RemoteDesktop]).unwrap();
        pc.work().undo_once_off(true).unwrap();
        pc.work().make(&[ClipboardHistory]).unwrap();
        pc.work().recover(false).unwrap();
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.at(RemoteDesktop), Some(1));
    }

    #[test]
    fn a_failed_change_is_never_claimed_after_a_manual_repair() {
        for ignored in [false, true] {
            let pc = Pc::new();
            pc.ignored.set(ignored);
            pc.stuck.set((!ignored).then_some(RemoteDesktop));
            pc.work().make(&[RemoteDesktop]).unwrap_err();
            assert!(!pc.noted());
            pc.ignored.set(false);
            pc.stuck.set(None);
            pc.put((RemoteDesktop, None), Some(0));
            pc.work().recover(false).unwrap();
            assert!(pc.turn_off().unwrap());
            assert_eq!(pc.at(RemoteDesktop), Some(0));
        }
    }

    #[test]
    fn a_failed_press_preserves_the_rest_of_a_pending_restore() {
        let pc = Pc::new();
        pc.work().make(&[ChildSessions]).unwrap();
        pc.work().undo_once_off(true).unwrap();
        pc.stuck.set(Some(RemoteDesktop));
        pc.work().make(&[RemoteDesktop]).unwrap_err();
        pc.put((RemoteDesktop, None), Some(0));
        pc.stuck.set(None);
        assert!(pc.work().put_back().unwrap());
        assert_eq!(pc.at(ChildSessions), Some(0));
        assert_eq!(pc.at(RemoteDesktop), Some(0));
    }

    #[test]
    fn a_downgrade_keeps_new_switches_and_restores_the_ones_it_knows() {
        use serde_json::json;
        for (rdp, expected) in [
            (
                json!({"switch":"remote_desktop","before":1,"reachable":false}),
                1,
            ),
            // Earlier versions have no firewall observation to compare against.
            (json!({"switch":"remote_desktop","before":1}), 0),
        ] {
            let pc = Pc::new();
            let path = pc.folder.path().join(NOTE);
            let newer = json!({"switch":"newer","extra":[3,4]});
            std::fs::write(&path, json!({"changes":[newer, rdp]}).to_string()).unwrap();
            pc.put((RemoteDesktop, None), Some(0));
            let work = pc.work();
            work.make(&[ChildSessions]).unwrap();
            work.undo_once_off(true).unwrap();
            assert!(work.put_back().is_err());
            assert_eq!(pc.at(RemoteDesktop), Some(expected));
            assert_eq!(work.firewall_unknown(), expected == 0);
            assert_eq!(pc.at(ChildSessions), Some(0));
            let left: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(left["changes"], json!([newer]));
        }
    }

    #[test]
    fn uninstall_reports_each_unfinished_switch_and_keeps_going() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        pc.stuck.set(Some(ChildSessions));
        *pc.person.borrow_mut() = None;
        let error = pc.work().uninstall().unwrap_err().to_string();
        assert!(error.contains("child sessions"));
        assert!(error.contains("clipboard history") && error.contains("clipboard sync"));
        assert!(error.contains("another Windows account") && error.contains("sign in"));
        assert!(!error.contains("ann"));
        assert_eq!(pc.at(RemoteDesktop), Some(1));
        assert_eq!(
            pc.work().made().unwrap(),
            [ChildSessions, ClipboardHistory, ClipboardSync]
        );
    }

    #[test]
    fn a_note_write_error_does_not_stop_the_rest_of_the_restore() {
        let pc = Pc::new();
        let before = pc.all();
        pc.work().make(&ALL).unwrap();
        pc.lose_note.set(true);
        assert!(pc.turn_off().is_err());
        assert_eq!(pc.all(), before);
    }
}
