//! What Work needs before it starts. Only its saved settings exist here; they are read with the
//! checks Linux makes (`rust/linux/io/src/workstation/supervisor/setup.rs`).
use crate::workstation::unsupported;
use anyhow::Result;
use std::{fs::File, path::Path};

pub fn policy_exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            anyhow::ensure!(meta.is_file(), "not a regular policy file");
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Reading an existing policy is independent of starting a Windows child
/// session. Reject links and other users' files. The host's own that others may
/// change, as a terminal on Ubuntu leaves them, are taken back: that is no reason
/// to keep Work closed (#331).
pub fn pin_policy(path: &Path, directory: bool) -> Result<File> {
    use crate::user_folder::{open_below, open_directory};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    const OTHERS_WRITE: u32 = 0o022;
    let file = if directory {
        open_directory(path)?
    } else {
        let root = open_directory(path.parent().ok_or_else(unsupported)?)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(unsupported)?;
        open_below(&root, &[name], libc::O_RDONLY)?
    };
    let meta = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        (directory || meta.is_file()) && meta.uid() == uid,
        "work policy must belong to the host user"
    );
    if meta.mode() & OTHERS_WRITE != 0 {
        // Through the open file: its name may lead elsewhere by now.
        let private = meta.mode() & 0o7777 & !OTHERS_WRITE;
        file.set_permissions(std::fs::Permissions::from_mode(private))?;
        // Some file systems take the call and change nothing.
        anyhow::ensure!(
            file.metadata()?.mode() & OTHERS_WRITE == 0,
            "work policy must be private to the host user"
        );
        tracing::info!(
            "others could change {}, now only its owner can",
            path.display()
        );
    }
    Ok(file)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardPreflight {
    Clear,
    HistoryEnabled,
    RoamingEnabled,
    BothEnabled,
    Unknown,
}
pub fn clipboard_privacy_preflight() -> ClipboardPreflight {
    ClipboardPreflight::Unknown
}

pub const UNAVAILABLE: &str = "The second desktop isn't available on macOS yet.";
pub fn installed(_audio: bool) -> bool {
    false
}
pub fn preflight(_audio: bool) -> Result<(), &'static str> {
    Err(UNAVAILABLE)
}
pub fn signed_in() -> Result<(), &'static str> {
    Err(UNAVAILABLE)
}
/// No session of Work can have been left open.
pub fn confirm_closed(_profile: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn a_policy_others_could_change_is_taken_back_and_a_link_refused() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let folder = root.join("rubylight");
        let policy = folder.join("policy.json");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&policy, "{}").unwrap();
        let set = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let mode = |path: &Path| path.metadata().unwrap().mode() & 0o7777;
        for (before, after) in [(0o775, 0o755), (0o777, 0o755), (0o700, 0o700)] {
            set(&folder, before);
            pin_policy(&folder, true).unwrap();
            assert_eq!(mode(&folder), after, "folder {before:o}");
        }
        for (before, after) in [(0o664, 0o644), (0o666, 0o644), (0o600, 0o600)] {
            set(&policy, before);
            pin_policy(&policy, false).unwrap();
            assert_eq!(mode(&policy), after, "file {before:o}");
        }
        set(&policy, 0o664);
        symlink(&policy, folder.join("link.json")).unwrap();
        symlink(&folder, root.join("elsewhere")).unwrap();
        pin_policy(&folder.join("link.json"), false).unwrap_err();
        pin_policy(&root.join("elsewhere"), true).unwrap_err();
        pin_policy(&root.join("elsewhere/policy.json"), false).unwrap_err();
        assert_eq!(mode(&policy), 0o664, "what a link leads to stays as it is");
    }
}
