//! What Rubylight changes in Windows for Work, and the way back.
//!
//! Each change is noted on disk before it is made, so that a crash, an update or a restart loses
//! none. Turning Work off puts each one back, once, and the uninstaller does the same. A switch that
//! already stood as Work needs it is somebody else's and never noted. One that has changed since, or
//! that somebody needs by now, is left alone.

use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

/// The note's name in the host's folder. It stands there as long as something may be ours.
pub const NOTE: &str = "work-windows-changes.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands>;
    fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()>;
    /// The account of the person at the PC.
    fn account(&self) -> io::Result<String>;
    /// Whether the firewall lets other PCs reach Remote Desktop. `None`: nobody knows.
    fn reachable(&self) -> Option<bool>;
    /// Whether somebody besides Work has a session open that hangs on `switch`.
    fn in_use(&self, switch: Switch) -> io::Result<bool>;
}

impl<W: Windows + ?Sized> Windows for Box<W> {
    fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands> {
        (**self).stands(switch, account)
    }
    fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()> {
        (**self).set(switch, account, value)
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
    before: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    /// [`Windows::reachable`] as it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reachable: Option<bool>,
}

#[derive(Default, Serialize, Deserialize)]
struct Note {
    /// Work is being turned off. Only then does anything go back: what is noted may also have been
    /// changed for a setup that waits for a new sign-in.
    #[serde(default)]
    undo: bool,
    changes: Vec<Change>,
}

pub struct Changes<W> {
    windows: W,
    note: PathBuf,
}

impl<W: Windows> Changes<W> {
    /// `directory` is the host's own. Only one at a time may change or put back.
    pub fn new(windows: W, directory: &Path) -> Self {
        Self {
            windows,
            note: directory.join(NOTE),
        }
    }

    fn read(&self) -> Note {
        let bytes = match std::fs::read(&self.note) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Note::default(),
            Err(error) => {
                tracing::warn!(%error, "the note of what Work changed in Windows can't be read");
                return Note::default();
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(%error, "the note of what Work changed in Windows is damaged");
            Note::default()
        })
    }

    fn write(&self, note: &Note) -> io::Result<()> {
        if note.changes.is_empty() {
            return match std::fs::remove_file(&self.note) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec(note)?;
        crate::state::atomic_write(&self.note, &bytes).map_err(io::Error::other)
    }

    /// The switches that are noted as changed for Work.
    pub fn made(&self) -> Vec<Switch> {
        let mut made = Vec::new();
        for change in self.read().changes {
            if !made.contains(&change.switch) {
                made.push(change.switch);
            }
        }
        made
    }

    /// Sets `switches` as Work needs them, after somebody said yes to exactly these. The answer
    /// leaves out what stood right already.
    pub fn make(&self, switches: &[Switch]) -> io::Result<Vec<Switch>> {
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
            let mut note = self.read();
            note.undo = false;
            // Somebody switched it back since an earlier yes, and that is how it stood before.
            note.changes
                .retain(|change| change.switch != switch || change.account != account);
            note.changes.push(Change {
                switch,
                before,
                account: account.clone(),
                reachable: (switch == Switch::RemoteDesktop)
                    .then(|| self.windows.reachable())
                    .flatten(),
            });
            self.write(&note)?;
            self.windows.set(switch, account.as_deref(), wanted)?;
            if self.windows.stands(switch, account.as_deref())? != Stands::At(wanted) {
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
        let mut note = self.read();
        if note.changes.is_empty() || note.undo == undo {
            return Ok(());
        }
        note.undo = undo;
        self.write(&note)
    }

    /// Once when the host starts. What does not stand as it was left is no longer ours, also if
    /// somebody sets it the same way later.
    pub fn recover(&self, work_is_on: bool) -> io::Result<()> {
        let mut note = self.read();
        let (undo, count) = (note.undo, note.changes.len());
        note.undo &= !work_is_on;
        note.changes.retain(|change| {
            let stands = self
                .windows
                .stands(change.switch, change.account.as_deref());
            !matches!(stands, Ok(Stands::At(value)) if value != Some(change.switch.wanted()))
        });
        if count == note.changes.len() && undo == note.undo {
            return Ok(());
        }
        self.write(&note)
    }

    /// With Work off and its session gone: each change goes back once, if it is still as it was left
    /// and nobody else needs it. Whether nothing is left to do: another account's own settings wait
    /// until it is signed in, and what failed is tried again.
    pub fn put_back(&self) -> io::Result<bool> {
        let mut note = self.read();
        if !note.undo {
            return Ok(true);
        }
        let mut failed = None;
        for change in note.changes.clone() {
            match self.put_one_back(&change) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    failed.get_or_insert(error);
                    continue;
                }
            }
            note.changes.retain(|other| *other != change);
            self.write(&note)?;
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(note.changes.is_empty()),
        }
    }

    /// Whether `change` is over, one way or the other.
    fn put_one_back(&self, change: &Change) -> io::Result<bool> {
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
        let opened = switch == Switch::RemoteDesktop
            && reachable != Some(true)
            && self.windows.reachable() == Some(true);
        if opened || self.windows.in_use(switch)? {
            tracing::info!(
                ?switch,
                opened,
                "somebody needs what Work changed, so it stays"
            );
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
            self.writes.set(self.writes.get() + 1);
            self.put((switch, account.map(str::to_owned)), value);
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
        assert_eq!(pc.work().made(), ALL);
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
        assert_eq!(pc.work().made(), [RemoteDesktop]);
    }

    #[test]
    fn a_switch_that_stood_right_already_is_somebody_elses() {
        let pc = Pc::new();
        pc.put((RemoteDesktop, None), Some(0));
        pc.put((ChildSessions, None), Some(1));
        let changed = pc.work().make(&ALL).unwrap();
        assert_eq!(changed, [ClipboardHistory, ClipboardSync]);
        assert_eq!(pc.work().made(), changed);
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
        assert_eq!(pc.work().made(), [ChildSessions, ClipboardSync]);
        // Set the same way later, but by the person: not ours any more.
        pc.put((RemoteDesktop, None), Some(0));
        pc.put((ChildSessions, None), Some(0));
        // Since the last start, and to something else than it was before Work.
        pc.put((ClipboardSync, Some("ann".into())), Some(1));
        assert!(pc.turn_off().unwrap());
        assert_eq!(pc.all(), [Some(0), Some(0), Some(1), Some(1)]);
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

        // It was open all along, so that says nothing. Neither does a firewall that can't be read.
        for (then, now) in [(Some(true), Some(true)), (Some(false), None), (None, None)] {
            let pc = Pc::new();
            pc.reachable.set(then);
            pc.work().make(&[RemoteDesktop]).unwrap();
            pc.reachable.set(now);
            assert!(pc.turn_off().unwrap());
            assert_eq!(pc.at(RemoteDesktop), Some(1), "{then:?} {now:?}");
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
            assert!(!pc.work().made().contains(&last), "it never changed");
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
    fn a_setup_that_waits_for_a_new_sign_in_keeps_its_changes() {
        let pc = Pc::new();
        pc.work().make(&ALL).unwrap();
        // Work is not on yet, and the host starts anew after the sign-out.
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
        assert_eq!(pc.work().made(), [ChildSessions]);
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
    fn a_damaged_note_changes_nothing() {
        let pc = Pc::new();
        std::fs::write(pc.folder.path().join(NOTE), "{").unwrap();
        pc.put((RemoteDesktop, None), Some(0));
        assert!(pc.turn_off().unwrap());
        assert_eq!((pc.at(RemoteDesktop), pc.writes.get()), (Some(0), 0));
    }
}
