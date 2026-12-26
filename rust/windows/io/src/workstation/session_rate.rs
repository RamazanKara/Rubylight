//! The registry's part of [`butterpollo_session::workstation::session_rate`], and the one owner of
//! it in this process. Work and background games open their hidden sessions through it.

use butterpollo_session::workstation::session_rate::{
    FAST_INTERVAL_MS, INTERVAL_MS, KEY, NAME, Raised, SessionRate, Stands, Value,
};
use std::{io, path::Path, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, WIN32_ERROR},
        System::Registry::*,
    },
    core::{HSTRING, Owned},
};

pub struct Registry {
    root: HKEY,
    key: HSTRING,
}
// SAFETY: a predefined root key is a constant, not a handle that a thread owns.
unsafe impl Send for Registry {}
// SAFETY: as above, and nothing here changes after it was made.
unsafe impl Sync for Registry {}

fn done(result: WIN32_ERROR) -> io::Result<()> {
    result.ok().map_err(io::Error::from)
}

impl Registry {
    fn machine() -> Self {
        Self {
            root: HKEY_LOCAL_MACHINE,
            key: KEY.into(),
        }
    }
    fn open(&self, access: REG_SAM_FLAGS) -> io::Result<Owned<HKEY>> {
        let mut key = HKEY::default();
        // SAFETY: the name is terminated, and a key that opened is closed once by its owner.
        unsafe {
            done(RegOpenKeyExW(
                self.root,
                &self.key,
                None,
                access | KEY_WOW64_64KEY,
                &mut key,
            ))?;
            Ok(Owned::new(key))
        }
    }
}

impl Value for Registry {
    fn stands(&self) -> io::Result<Stands> {
        let key = self.open(KEY_QUERY_VALUE)?;
        let mut kind = REG_VALUE_TYPE::default();
        let mut data = [0; 4];
        let mut len = data.len() as u32;
        // SAFETY: the key is open, and `len` is the size of `data` in bytes.
        let result = unsafe {
            RegQueryValueExW(
                *key,
                &HSTRING::from(NAME),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut len),
            )
        };
        match result {
            ERROR_FILE_NOT_FOUND => return Ok(Stands::Nothing),
            ERROR_MORE_DATA => return Ok(Stands::Theirs),
            result => done(result)?,
        }
        let ours = kind == REG_DWORD
            && len == 4
            && [INTERVAL_MS, FAST_INTERVAL_MS].contains(&u32::from_ne_bytes(data));
        Ok(if ours {
            Stands::Interval(u32::from_ne_bytes(data))
        } else {
            Stands::Theirs
        })
    }

    fn set(&self, interval_ms: u32) -> io::Result<()> {
        let key = self.open(KEY_SET_VALUE)?;
        // SAFETY: the key is open, and the four bytes live through the call.
        done(unsafe {
            RegSetValueExW(
                *key,
                &HSTRING::from(NAME),
                None,
                REG_DWORD,
                Some(&interval_ms.to_ne_bytes()),
            )
        })
    }

    fn remove(&self) -> io::Result<()> {
        let key = self.open(KEY_SET_VALUE)?;
        // SAFETY: the key is open and the name is terminated.
        done(unsafe { RegDeleteValueW(*key, &HSTRING::from(NAME)) })
    }

    fn save(&self) -> io::Result<()> {
        let key = self.open(KEY_QUERY_VALUE)?;
        // SAFETY: the key is open, with the right that this call asks for.
        done(unsafe { RegFlushKey(*key) })
    }
}

/// One for all sessions: two that open at once must know of each other.
static OWNER: OnceLock<SessionRate<Registry>> = OnceLock::new();

/// Once when the host starts, before it opens any session: puts back what a crash left.
/// `directory` is the host's own, where the note lies.
pub fn recover(directory: &Path) {
    let owner = OWNER.get_or_init(|| SessionRate::new(Registry::machine(), directory));
    if let Err(error) = owner.recover() {
        tracing::warn!(%error, "Windows' drawing rate for new remote sessions could not be put back yet");
    }
}

/// While the answer lives, Windows opens hidden sessions that it draws about 60 times a second,
/// or 125 times where `fps` is above 60.
/// Without it a session opens as well, and Windows draws it about 30 times.
pub fn raise(fps: u32) -> Option<Raised<'static, Registry>> {
    let raised = OWNER
        .get()
        .ok_or_else(|| io::Error::other("the host has not looked for a note yet"))
        .and_then(|owner| {
            owner.raise(if fps > 60 {
                FAST_INTERVAL_MS
            } else {
                INTERVAL_MS
            })
        });
    match raised {
        Ok(raised) => Some(raised),
        Err(error) => {
            tracing::warn!(%error, "this hidden session opens with 30 pictures a second: Windows' drawing rate could not be changed for it");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(Registry);
    impl Scratch {
        fn new(name: &str) -> Self {
            let key = HSTRING::from(format!(
                r"Software\RubylightSessionRate-{name}-{}",
                std::process::id()
            ));
            let mut made = HKEY::default();
            // SAFETY: the name is terminated, and the new key is closed once by its owner.
            unsafe {
                done(RegCreateKeyW(HKEY_CURRENT_USER, &key, &mut made)).unwrap();
                drop(Owned::new(made));
            }
            Self(Registry {
                root: HKEY_CURRENT_USER,
                key,
            })
        }
        fn write(&self, kind: REG_VALUE_TYPE, data: &[u8]) {
            let key = self.0.open(KEY_SET_VALUE).unwrap();
            // SAFETY: the key is open, and `data` lives through the call.
            done(unsafe { RegSetValueExW(*key, &HSTRING::from(NAME), None, kind, Some(data)) })
                .unwrap();
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            // SAFETY: only the key this test made.
            unsafe {
                let _ = RegDeleteKeyW(self.0.root, &self.0.key);
            }
        }
    }

    #[test]
    fn the_registry_tells_our_number_from_every_other_value() {
        let scratch = Scratch::new("kinds");
        let registry = &scratch.0;
        assert_eq!(registry.stands().unwrap(), Stands::Nothing);
        for ours in [INTERVAL_MS, FAST_INTERVAL_MS] {
            registry.set(ours).unwrap();
            assert_eq!(registry.stands().unwrap(), Stands::Interval(ours));
        }
        registry.remove().unwrap();
        registry.save().unwrap();
        assert_eq!(registry.stands().unwrap(), Stands::Nothing);
        for (kind, data) in [
            (REG_DWORD, &(INTERVAL_MS + 1).to_ne_bytes()[..]),
            (REG_BINARY, &INTERVAL_MS.to_ne_bytes()[..]),
            (REG_DWORD, &[][..]),
            (REG_SZ, &[b'1', 0, b'5', 0, 0, 0][..]),
        ] {
            scratch.write(kind, data);
            assert_eq!(registry.stands().unwrap(), Stands::Theirs, "{data:?}");
        }
    }

    #[test]
    fn an_opening_leaves_the_registry_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let scratch = Scratch::new("opening");
        let machine = Registry {
            root: scratch.0.root,
            key: scratch.0.key.clone(),
        };
        let rate = SessionRate::new(machine, folder.path());
        let raised = rate.raise(FAST_INTERVAL_MS).unwrap();
        assert_eq!(
            scratch.0.stands().unwrap(),
            Stands::Interval(FAST_INTERVAL_MS)
        );
        drop(raised);
        assert_eq!(scratch.0.stands().unwrap(), Stands::Nothing);
        assert_eq!(folder.path().read_dir().unwrap().count(), 0);
    }
}
