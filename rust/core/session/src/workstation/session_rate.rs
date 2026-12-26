//! How often Windows draws a hidden session, without a lasting change to the PC.
//!
//! Windows draws a remote session about 30 times a second, unless a value in its registry asks
//! for more. It reads that value while a session is opened, and the session keeps its rate until
//! it ends. So the value stands there only for the seconds of an opening: note on disk, set, open,
//! put back. "Connected" is too early for that: Windows may make the session's display a moment
//! later. Its first program is the proof. A host that ends in between puts it back when it starts again, or the uninstaller
//! does, by the same note.
//!
//! A value that somebody else set is used as it is and never touched, also when it appears while
//! ours stands there. Every opening goes through one [`SessionRate`], so that two at once don't
//! take each other's value for the PC's own.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Where Windows looks, below `HKEY_LOCAL_MACHINE`, and the number that asks for more: the
/// milliseconds between two pictures. Microsoft's own page names 15 for "60 frames a second", but
/// Windows then draws 66. Every picture would wait for its turn below the limit of 60, and each
/// eleventh would be left out. 17 gives 58, and each goes on as it comes.
pub const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations";
pub const NAME: &str = "DWMFRAMEINTERVAL";
pub const INTERVAL_MS: u32 = 17;
/// Asks for 125 pictures a second, for a stream of up to 120.
pub const FAST_INTERVAL_MS: u32 = 8;

/// The note's name in the host's folder. It stands there as long as the value may be ours.
pub const NOTE: &str = "session-rate-recovery.json";

// Keep the 8.1.3 and 8.1.4 note for 17 ms. Setup reads the same three records.
const NORMAL_NOTE: &[u8] = b"{\"before\":null}\n";
const FAST_NOTE: &[u8] = b"{\"before\":null,\"interval_ms\":8}\n";
const PROMOTING: &[u8] = b"{\"before\":null,\"interval_ms\":8,\"previous_ms\":17}\n";

/// What stands in the registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    Nothing,
    Interval(u32),
    /// Another number, or something that is no number.
    Theirs,
}

/// The one value in the registry.
pub trait Value {
    fn stands(&self) -> io::Result<Stands>;
    fn set(&self, interval_ms: u32) -> io::Result<()>;
    fn remove(&self) -> io::Result<()>;
    /// Writes what was changed to the disk. Windows does that by itself only some time later.
    fn save(&self) -> io::Result<()>;
}

pub struct SessionRate<V: Value> {
    value: V,
    note: PathBuf,
    /// How many sessions are being opened with our value, and which of ours stands there.
    openings: Mutex<(usize, u32)>,
}

impl<V: Value> SessionRate<V> {
    pub fn new(value: V, directory: &Path) -> Self {
        Self {
            value,
            note: directory.join(NOTE),
            openings: Mutex::new((0, INTERVAL_MS)),
        }
    }

    fn openings(&self) -> MutexGuard<'_, (usize, u32)> {
        self.openings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts back what a host left that ended while it opened a session.
    pub fn recover(&self) -> io::Result<()> {
        let openings = self.openings();
        if openings.0 == 0 {
            self.put_back(None)?;
        }
        Ok(())
    }

    /// Lets the session that is opened next be drawn faster, until the answer is dropped. After an
    /// error nothing of ours stands there, and the session opens as Windows draws it by itself.
    /// Two openings at once share the faster of their rates, which draws the other's session more
    /// often than it needs.
    pub fn raise(&self, interval_ms: u32) -> io::Result<Raised<'_, V>> {
        let mut openings = self.openings();
        if openings.0 > 0 {
            if interval_ms < openings.1 && self.value.stands()? == Stands::Interval(openings.1) {
                // A crash during promotion can leave either write in the registry.
                self.write_note(interval_ms, true)?;
                self.value.set(interval_ms)?;
                openings.1 = interval_ms;
            }
        } else {
            self.put_back(None)?;
            if self.value.stands()? != Stands::Nothing {
                return Ok(Raised(None));
            }
            self.write_note(interval_ms, false)?;
            if let Err(error) = self.value.set(interval_ms) {
                let _ = self.put_back(Some(interval_ms));
                return Err(error);
            }
            openings.1 = interval_ms;
        }
        openings.0 += 1;
        Ok(Raised(Some(self)))
    }

    fn write_note(&self, interval_ms: u32, promoting: bool) -> io::Result<()> {
        let note = if promoting {
            PROMOTING
        } else if interval_ms == FAST_INTERVAL_MS {
            FAST_NOTE
        } else {
            NORMAL_NOTE
        };
        crate::state::atomic_write(&self.note, note).map_err(io::Error::other)
    }

    fn put_back(&self, live: Option<u32>) -> io::Result<()> {
        if !self.note.try_exists()? {
            return Ok(());
        }
        if let Stands::Interval(ms) = self.value.stands()?
            && match live {
                Some(expected) => ms == expected,
                None => match std::fs::read(&self.note)?.as_slice() {
                    NORMAL_NOTE => ms == INTERVAL_MS,
                    FAST_NOTE => ms == FAST_INTERVAL_MS,
                    PROMOTING => matches!(ms, INTERVAL_MS | FAST_INTERVAL_MS),
                    _ => false,
                },
            }
        {
            self.value.remove()?;
        }
        // A power cut before Windows has saved this brings our value back. Without the note it
        // would then be taken for somebody else's for good.
        self.value.save()?;
        std::fs::remove_file(&self.note)
    }
}

/// Our value stands there, if nobody else's did.
#[must_use = "the value goes back as soon as this is dropped"]
pub struct Raised<'a, V: Value>(Option<&'a SessionRate<V>>);

impl<V: Value> Drop for Raised<'_, V> {
    fn drop(&mut self) {
        let Some(rate) = self.0 else {
            return;
        };
        let mut openings = rate.openings();
        openings.0 -= 1;
        if openings.0 == 0
            && let Err(error) = rate.put_back(Some(openings.1))
        {
            // The note stays: the next opening or the next start tries again.
            tracing::warn!(%error, "Windows' drawing rate for new remote sessions could not be put back yet");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[derive(Default)]
    struct Registry {
        stands: Option<u32>,
        locked: bool,
        /// What a power cut leaves, and whether Windows refuses to write it.
        saved: Option<u32>,
        unwritable: bool,
        /// Whether the note was on disk each time the value was set.
        noted: Vec<bool>,
    }
    const OURS: u32 = INTERVAL_MS;
    const FAST: u32 = FAST_INTERVAL_MS;
    const GUIDE: u32 = 2;

    struct Fake(Arc<Mutex<Registry>>, PathBuf);
    impl Fake {
        fn change(&self, to: Option<u32>) -> io::Result<()> {
            let mut registry = self.0.lock().unwrap();
            if registry.locked {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if to.is_some() {
                registry.noted.push(self.1.exists());
            }
            registry.stands = to;
            Ok(())
        }
    }
    impl Value for Fake {
        fn stands(&self) -> io::Result<Stands> {
            Ok(match self.0.lock().unwrap().stands {
                None => Stands::Nothing,
                Some(ms @ (OURS | FAST)) => Stands::Interval(ms),
                Some(_) => Stands::Theirs,
            })
        }
        fn set(&self, interval_ms: u32) -> io::Result<()> {
            self.change(Some(interval_ms))
        }
        fn remove(&self) -> io::Result<()> {
            self.change(None)
        }
        fn save(&self) -> io::Result<()> {
            let mut registry = self.0.lock().unwrap();
            if registry.unwritable {
                return Err(io::ErrorKind::Other.into());
            }
            registry.saved = registry.stands;
            Ok(())
        }
    }

    struct Pc {
        directory: tempfile::TempDir,
        registry: Arc<Mutex<Registry>>,
    }
    impl Pc {
        fn new(stands: Option<u32>) -> Self {
            Self {
                directory: tempfile::tempdir().unwrap(),
                registry: Arc::new(Mutex::new(Registry {
                    stands,
                    ..Default::default()
                })),
            }
        }
        /// The host as it starts.
        fn host(&self) -> SessionRate<Fake> {
            let fake = Fake(self.registry.clone(), self.directory.path().join(NOTE));
            SessionRate::new(fake, self.directory.path())
        }
        fn stands(&self) -> Option<u32> {
            self.registry.lock().unwrap().stands
        }
        fn set(&self, stands: Option<u32>) {
            self.registry.lock().unwrap().stands = stands;
        }
        fn lock(&self, locked: bool) {
            self.registry.lock().unwrap().locked = locked;
        }
        fn noted(&self) -> bool {
            self.directory.path().join(NOTE).exists()
        }
    }

    #[test]
    fn the_value_stands_there_only_while_a_session_is_opened() {
        let pc = Pc::new(None);
        let host = pc.host();
        for _ in 0..2 {
            let raised = host.raise(OURS).unwrap();
            assert_eq!((pc.stands(), pc.noted()), (Some(OURS), true));
            // The same when the opening fails or runs out of time.
            drop(raised);
            assert_eq!((pc.stands(), pc.noted()), (None, false));
        }
        assert_eq!(pc.registry.lock().unwrap().noted, [true, true]);
    }

    #[test]
    fn two_openings_at_once_share_the_faster_rate_and_leave_nothing() {
        for (first, second) in [(OURS, FAST), (FAST, OURS)] {
            let pc = Pc::new(None);
            let host = pc.host();
            let slow = host.raise(first).unwrap();
            let fast = host.raise(second).unwrap();
            assert_eq!(pc.stands(), Some(FAST));
            drop(slow);
            assert_eq!((pc.stands(), pc.noted()), (Some(FAST), true));
            drop(fast);
            assert_eq!((pc.stands(), pc.noted()), (None, false));
        }
    }

    #[test]
    fn a_value_somebody_else_set_is_used_and_left_alone() {
        // Our own number without our note is somebody else's as well.
        for theirs in [GUIDE, OURS] {
            let pc = Pc::new(Some(theirs));
            let host = pc.host();
            drop(host.raise(OURS).unwrap());
            host.recover().unwrap();
            assert_eq!((pc.stands(), pc.noted()), (Some(theirs), false));
            assert!(pc.registry.lock().unwrap().noted.is_empty());
        }
        // It came, or ours went, while a session was opened.
        for theirs in [Some(GUIDE), None] {
            let pc = Pc::new(None);
            let host = pc.host();
            let raised = host.raise(OURS).unwrap();
            pc.set(theirs);
            drop(raised);
            assert_eq!((pc.stands(), pc.noted()), (theirs, false));
        }
    }

    #[test]
    fn only_the_interval_we_set_goes_back() {
        for (ours, theirs) in [(OURS, FAST), (FAST, OURS)] {
            let pc = Pc::new(None);
            let host = pc.host();
            let raised = host.raise(ours).unwrap();
            pc.set(Some(theirs));
            drop(raised);
            assert_eq!(pc.stands(), Some(theirs));

            pc.set(None);
            std::mem::forget(host.raise(ours).unwrap());
            pc.set(Some(theirs));
            pc.host().recover().unwrap();
            assert_eq!(pc.stands(), Some(theirs));
        }
        for ms in [OURS, FAST] {
            let pc = Pc::new(Some(ms));
            std::fs::write(pc.directory.path().join(NOTE), PROMOTING).unwrap();
            pc.host().recover().unwrap();
            assert_eq!(pc.stands(), None);
        }
    }

    #[test]
    fn two_sessions_opened_at_once_leave_nothing_behind() {
        let pc = Pc::new(None);
        let host = pc.host();
        let first = host.raise(OURS).unwrap();
        let second = host.raise(OURS).unwrap();
        drop(first);
        assert_eq!((pc.stands(), pc.noted()), (Some(OURS), true));
        host.recover().unwrap();
        assert_eq!(pc.stands(), Some(OURS), "the second one still opens");
        drop(second);
        assert_eq!((pc.stands(), pc.noted()), (None, false));

        let together = Barrier::new(8);
        std::thread::scope(|threads| {
            for _ in 0..8 {
                threads.spawn(|| {
                    together.wait();
                    for _ in 0..50 {
                        let raised = host.raise(OURS).unwrap();
                        assert_eq!(pc.stands(), Some(OURS));
                        drop(raised);
                    }
                });
            }
        });
        assert_eq!((pc.stands(), pc.noted()), (None, false));
    }

    #[test]
    fn the_next_start_puts_back_what_a_crash_left() {
        for (since, after) in [(Some(OURS), None), (Some(GUIDE), Some(GUIDE)), (None, None)] {
            let pc = Pc::new(None);
            let host = pc.host();
            std::mem::forget(host.raise(OURS).unwrap());
            pc.set(since);
            pc.host().recover().unwrap();
            assert_eq!((pc.stands(), pc.noted()), (after, false));
        }
        // Without a start in between, the next opening does it, and its own value goes as well.
        let pc = Pc::new(None);
        std::mem::forget(pc.host().raise(OURS).unwrap());
        let host = pc.host();
        drop(host.raise(OURS).unwrap());
        assert_eq!((pc.stands(), pc.noted()), (None, false));
    }

    #[test]
    fn a_registry_that_refuses_leaves_no_trace_and_is_asked_again() {
        let pc = Pc::new(None);
        let host = pc.host();
        pc.lock(true);
        assert!(host.raise(OURS).is_err());
        assert_eq!((pc.stands(), pc.noted()), (None, false));
        pc.lock(false);
        let raised = host.raise(OURS).unwrap();
        pc.lock(true);
        drop(raised);
        assert_eq!((pc.stands(), pc.noted()), (Some(OURS), true));
        pc.lock(false);
        host.recover().unwrap();
        assert_eq!((pc.stands(), pc.noted()), (None, false));
    }

    #[test]
    fn a_power_cut_after_an_opening_leaves_no_value_without_its_note() {
        let pc = Pc::new(None);
        let host = pc.host();
        let open = |unwritable| {
            let raised = host.raise(OURS).unwrap();
            {
                // Windows happens to save its registry while the session opens.
                let mut registry = pc.registry.lock().unwrap();
                registry.saved = registry.stands;
                registry.unwritable = unwritable;
            }
            drop(raised);
        };
        let power_cut = || {
            let mut registry = pc.registry.lock().unwrap();
            registry.stands = registry.saved;
            registry.unwritable = false;
        };
        open(false);
        power_cut();
        assert_eq!((pc.stands(), pc.noted()), (None, false));

        // What can't be saved keeps its note, and the next start puts it back.
        open(true);
        assert_eq!((pc.stands(), pc.noted()), (None, true));
        power_cut();
        assert_eq!((pc.stands(), pc.noted()), (Some(OURS), true));
        pc.host().recover().unwrap();
        power_cut();
        assert_eq!((pc.stands(), pc.noted()), (None, false));

        // Also when the value is gone already and only the note is left.
        open(true);
        pc.registry.lock().unwrap().unwritable = false;
        pc.host().recover().unwrap();
        power_cut();
        assert_eq!((pc.stands(), pc.noted()), (None, false));
    }

    #[test]
    fn nothing_is_set_that_could_not_be_noted() {
        let pc = Pc::new(None);
        std::fs::create_dir(pc.directory.path().join(NOTE)).unwrap();
        assert!(pc.host().raise(OURS).is_err());
        assert_eq!(pc.stands(), None);
        assert!(pc.registry.lock().unwrap().noted.is_empty());
    }
}
