//! Whether a background game has Rubylight's own XInput library beside it.
//!
//! The owner of the PC copies the library from the folder `own-pad` of Rubylight into the
//! folder of the game, under each name a game loads XInput by. Rubylight never writes into a
//! game's folder. A game counts as having the library only if every one of those names beside
//! it is byte for byte the file this Rubylight shipped under that name: one name left to
//! Windows, or another library under one, could show the game the controllers of the PC. Each
//! shipped file carries a signature of its own, so the three differ. After an update of
//! Rubylight the copies are older than the shipped files and no longer count.
//!
//! The library is built for 64-bit programs. A 32-bit game cannot load it and may end up with
//! the one of Windows, so such a game never counts.
//!
//! This is the word of the owner about the game, checked once at its start. It is no barrier
//! against a game that reads controllers some other way, or whose `.exe` only starts the
//! program that does, see `butterpollo_session::workstation::game::controllers::PadReader`.
//!
//! The host reads these files with its own rights, and the folder of a game is the user's to
//! write. So no link is followed, and no more is read than the library is large.

use butterpollo_own_pad::LIBRARY_NAMES;
use std::{
    fs::File,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

/// Where the package keeps the library, beside the host.
const FOLDER: &str = "own-pad";
/// The library is a few hundred kilobytes. Nothing larger is read.
const LARGEST: u64 = 8 << 20;

/// Whether the game at `game` reads its pad through the library.
pub(super) fn beside(game: &Path) -> bool {
    let host = std::env::current_exe().ok();
    let shipped = host.as_deref().and_then(Path::parent);
    let (Some(shipped), Some(folder)) = (shipped, game.parent()) else {
        return false;
    };
    match found(folder, &shipped.join(FOLDER)) {
        Found::Everywhere if !is_64_bit(game) => {
            tracing::warn!(
                "the background game is no 64-bit program and cannot load Rubylight's XInput library beside it: it is checked like a game without it"
            );
            false
        }
        Found::Everywhere => {
            tracing::info!(
                "the background game has Rubylight's XInput library beside it: only its own pad concerns it"
            );
            true
        }
        Found::Nowhere => false,
        Found::NotEverywhere => {
            tracing::warn!(
                "an XInput library beside the background game is not this Rubylight's under every name, so the game counts as one that reads every controller"
            );
            false
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// Under every name, and each is the shipped file.
    Everywhere,
    /// No XInput library is beside the game.
    Nowhere,
    NotEverywhere,
}

/// `folder` is the game's and `shipped` the one of this Rubylight's library.
fn found(folder: &Path, shipped: &Path) -> Found {
    let ours = |name: &&str| {
        let shipped = read(&shipped.join(name));
        shipped.is_some() && shipped == read(&folder.join(name))
    };
    let there = |name: &&str| folder.join(name).symlink_metadata().is_ok();
    if LIBRARY_NAMES.iter().all(ours) {
        Found::Everywhere
    } else if LIBRARY_NAMES.iter().any(there) {
        Found::NotEverywhere
    } else {
        Found::Nowhere
    }
}

/// The file itself, never what a link in its place points to.
fn open(file: &Path) -> Option<File> {
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(file)
        .ok()?;
    let facts = file.metadata().ok()?;
    let link = facts.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    (facts.is_file() && !link).then_some(file)
}

fn read(file: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    (open(file)?.take(LARGEST + 1).read_to_end(&mut bytes)).ok()?;
    let len = u64::try_from(bytes.len()).ok()?;
    (1..=LARGEST).contains(&len).then_some(bytes)
}

/// Whether the program at `program` is one for 64-bit x86, as its header says.
fn is_64_bit(program: &Path) -> bool {
    let mut header = Vec::new();
    let read = open(program).and_then(|file| file.take(4096).read_to_end(&mut header).ok());
    read.is_some() && machine(&header) == Some(AMD64)
}

/// `IMAGE_FILE_MACHINE_AMD64`.
const AMD64: u16 = 0x8664;

/// The machine a Windows program is for: the field after the `PE` signature, which the
/// program's first header points to at offset 0x3C.
fn machine(header: &[u8]) -> Option<u16> {
    let at = |offset: usize, len: usize| header.get(offset..offset.checked_add(len)?);
    if at(0, 2)? != b"MZ" {
        return None;
    }
    let pe = u32::from_le_bytes(at(0x3C, 4)?.try_into().ok()?);
    let pe = usize::try_from(pe).ok()?;
    if at(pe, 4)? != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes(
        at(pe.checked_add(4)?, 2)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_counts_only_under_every_name_and_as_the_shipped_file() {
        let (shipped, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (shipped, folder) = (shipped.path(), folder.path());
        // Each name is signed by itself, so no two shipped files are the same.
        let release = |name: &str| format!("the library of this release as {name}");
        for name in LIBRARY_NAMES {
            std::fs::write(shipped.join(name), release(name)).unwrap();
        }
        assert_eq!(found(folder, shipped), Found::Nowhere);

        // One name is still the one of Windows.
        for name in &LIBRARY_NAMES[1..] {
            std::fs::write(folder.join(name), release(name)).unwrap();
        }
        assert_eq!(found(folder, shipped), Found::NotEverywhere);
        std::fs::write(folder.join(LIBRARY_NAMES[0]), release(LIBRARY_NAMES[0])).unwrap();
        assert_eq!(found(folder, shipped), Found::Everywhere);

        // The copy of an older release, the file of another name, an empty file and a folder.
        let name = folder.join(LIBRARY_NAMES[1]);
        let others = [
            "the library of the last release".to_owned(),
            release(LIBRARY_NAMES[0]),
            String::new(),
        ];
        for other in others {
            std::fs::write(&name, other).unwrap();
            assert_eq!(found(folder, shipped), Found::NotEverywhere);
        }
        std::fs::remove_file(&name).unwrap();
        std::fs::create_dir(&name).unwrap();
        assert_eq!(found(folder, shipped), Found::NotEverywhere);

        // A Rubylight without the library, such as a build from source, finds none.
        std::fs::remove_dir(&name).unwrap();
        std::fs::write(&name, release(LIBRARY_NAMES[1])).unwrap();
        assert_eq!(found(folder, shipped), Found::Everywhere);
        std::fs::remove_file(shipped.join(LIBRARY_NAMES[2])).unwrap();
        assert_eq!(found(folder, shipped), Found::NotEverywhere);
    }

    #[test]
    fn a_link_in_place_of_the_library_is_never_followed() {
        let (shipped, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (shipped, folder) = (shipped.path(), folder.path());
        for name in LIBRARY_NAMES {
            std::fs::write(shipped.join(name), name).unwrap();
            std::fs::write(folder.join(name), name).unwrap();
        }
        assert_eq!(found(folder, shipped), Found::Everywhere);
        // A link to the very file that was shipped still is no copy of it. Windows lets not
        // every user make one: without the right there is nothing to try.
        let name = folder.join(LIBRARY_NAMES[0]);
        std::fs::remove_file(&name).unwrap();
        let target = shipped.join(LIBRARY_NAMES[0]);
        if std::os::windows::fs::symlink_file(&target, &name).is_ok() {
            assert_eq!(
                std::fs::read(&name).unwrap(),
                std::fs::read(&target).unwrap()
            );
            assert!(read(&name).is_none());
            assert_eq!(found(folder, shipped), Found::NotEverywhere);
        }
    }

    #[test]
    fn only_a_64_bit_program_can_load_the_library() {
        let program = |machine: u16| {
            let mut header = vec![0; 0x100];
            header[..2].copy_from_slice(b"MZ");
            header[0x3C] = 0x80;
            header[0x80..0x84].copy_from_slice(b"PE\0\0");
            header[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
            header
        };
        assert_eq!(machine(&program(0x8664)), Some(AMD64));
        // 32-bit x86 and 64-bit ARM.
        assert_eq!(machine(&program(0x014C)), Some(0x014C));
        assert_eq!(machine(&program(0xAA64)), Some(0xAA64));
        // No program, one cut short, and one whose header points past its end.
        assert_eq!(machine(b"not a program"), None);
        assert_eq!(machine(&program(0x8664)[..0x85]), None);
        let mut far = program(0x8664);
        far[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(machine(&far), None);

        // This test is such a program, and a text file is none.
        assert!(is_64_bit(&std::env::current_exe().unwrap()));
        let folder = tempfile::tempdir().unwrap();
        let text = folder.path().join("game.exe");
        std::fs::write(&text, "MZ").unwrap();
        assert!(!is_64_bit(&text));
    }
}
