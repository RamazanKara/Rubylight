//! The Windows accounts of this PC that Work was turned on with. The host and its setup belong to
//! the PC, but Work opens the desktop of whoever is at it. So it begins by itself only for somebody
//! who wanted it. The numbers stay in this one file and are never shown or logged.

use std::{io, path::Path};

/// In the host's own folder, and apart from the setup: an earlier version refuses a setup with
/// something in it that it doesn't know.
pub const FILE: &str = "workstation-accounts.json";

/// `None`: no version that keeps this has turned Work on yet.
fn read(directory: &Path) -> io::Result<Option<Vec<String>>> {
    match std::fs::read(directory.join(FILE)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Somebody turned Work on with `account`. Others who did so before keep it.
pub fn add(directory: &Path, account: &str) -> io::Result<()> {
    // A damaged file begins anew with the one account that is certain.
    let mut accounts = read(directory).ok().flatten().unwrap_or_default();
    if accounts.iter().any(|known| known == account) {
        return Ok(());
    }
    accounts.push(account.to_owned());
    let bytes = serde_json::to_vec(&accounts)?;
    crate::state::atomic_write(&directory.join(FILE), &bytes).map_err(io::Error::other)
}

/// Work is off, for everybody.
pub fn forget(directory: &Path) -> io::Result<()> {
    match std::fs::remove_file(directory.join(FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether Work may begin for `account` without anybody asking. A setup from an earlier version
/// names nobody: with one account on the PC (`everybody`) it was that one, and otherwise somebody
/// has to ask first.
pub fn starts_for(
    directory: &Path,
    account: &str,
    everybody: impl FnOnce() -> Vec<String>,
) -> bool {
    match read(directory) {
        Ok(Some(accounts)) => accounts.iter().any(|known| known == account),
        Ok(None) => {
            let only = everybody() == [account];
            if only && let Err(error) = add(directory, account) {
                tracing::warn!(%error, "who turned Work on could not be noted");
            }
            only
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANNA: &str = "S-1-5-21-1-2-3-1001";
    const BEN: &str = "S-1-5-21-1-2-3-1002";

    #[test]
    fn work_begins_by_itself_only_for_who_turned_it_on() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let starts = |account| starts_for(dir, account, || panic!("somebody is noted"));
        add(dir, ANNA).unwrap();
        assert!(starts(ANNA));
        assert!(
            !starts(BEN),
            "the devices of one must not see the desktop of another"
        );
        // Ben presses for it too, and Anna keeps it.
        add(dir, BEN).unwrap();
        add(dir, BEN).unwrap();
        assert!(starts(ANNA) && starts(BEN));
        // Off and on again by one of them asks the other anew.
        forget(dir).unwrap();
        forget(dir).unwrap();
        add(dir, BEN).unwrap();
        assert!(starts(BEN) && !starts(ANNA));
    }

    #[test]
    fn a_setup_from_before_goes_on_by_itself_only_on_a_pc_with_one_account() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let both = || vec![ANNA.to_owned(), BEN.to_owned()];
        assert!(!starts_for(dir, ANNA, both) && !starts_for(dir, BEN, both));
        assert!(!starts_for(dir, ANNA, Vec::new));
        assert!(!starts_for(dir, BEN, || vec![ANNA.to_owned()]));
        assert!(starts_for(dir, ANNA, || vec![ANNA.to_owned()]));
        // Another account that comes later changes nothing for either.
        assert!(starts_for(dir, ANNA, both) && !starts_for(dir, BEN, both));
    }

    #[test]
    fn a_damaged_note_starts_nothing_until_somebody_asks() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        std::fs::write(dir.join(FILE), "[").unwrap();
        assert!(!starts_for(dir, ANNA, || vec![ANNA.to_owned()]));
        add(dir, ANNA).unwrap();
        assert!(starts_for(dir, ANNA, Vec::new));
    }
}
