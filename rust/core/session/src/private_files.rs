//! The files and folders of a profile that are for SYSTEM and administrators in the installed host's
//! profile. The rest has the rights of its folder (the launcher takes the port from it, see
//! `port_file`). Setup includes this module too, so it stays within std.
use std::path::{Path, PathBuf};

/// The settings, paired devices and the console's sign-in, the sign-in when it is kept apart,
/// the console's sessions and API tokens, host command hooks, and Work's accounts and Windows changes.
const FILES: [&str; 7] = [
    "sunshine.conf",
    "sunshine_state.json",
    "sunshine_credentials.json",
    "vibeshine_state.json",
    "hooks.json",
    "work-windows-changes.json",
    "workstation-accounts.json",
];
/// Keys, the keys of private networks, backups of the profile, and crash dumps.
const FOLDERS: [&str; 4] = ["credentials", "networks", "backups", "crashes"];
/// The file the installed host says its port in, for the launcher, which runs as the user.
pub const PORT_FILE: &str = "port.conf";
/// What follows the profile's name in the name of an older one that setup moved aside.
pub const PREVIOUS: &str = ".previous-";

/// What the name of a folder starts with in which a profile is imported, beside its place.
pub const IMPORTING: &str = ".butterpollo-import-";

/// What follows `file` in `name` if that is the file itself (nothing), a copy kept beside it
/// (`sunshine_state.json.bad.…`) or one being written (`.sunshine_state.json.….tmp`). Windows
/// ignores the case of names.
pub fn after<'a>(name: &'a str, file: &str) -> Option<&'a str> {
    [Some(name), name.strip_prefix('.')]
        .into_iter()
        .flatten()
        .find_map(|name| {
            let mut rest = name.chars();
            for wanted in file.chars() {
                if !rest.next()?.to_lowercase().eq(wanted.to_lowercase()) {
                    return None;
                }
            }
            let rest = rest.as_str();
            (rest.is_empty() || rest.starts_with('.')).then_some(rest)
        })
}

/// Whether `path` has the name of `file`, or of a copy of it ([`after`]).
fn stands_for(path: &Path, file: &str) -> bool {
    path.file_name()
        .is_some_and(|name| after(&name.to_string_lossy(), file).is_some())
}

/// Whether a file of this name is private: one of [`FILES`] or a copy of it.
pub fn is_private(path: &Path) -> bool {
    FILES.iter().any(|file| stands_for(path, file))
}

/// Whether `path`, beside the profile `current`, is an older version of it that was moved aside, or
/// an import that never finished.
fn is_previous(path: &Path, current: &Path) -> bool {
    let (Some(name), Some(current)) = (path.file_name(), current.file_name()) else {
        return false;
    };
    let name = name.to_string_lossy();
    name.starts_with(IMPORTING)
        || name
            .strip_prefix(&*current.to_string_lossy())
            .is_some_and(|rest| rest.starts_with(PREVIOUS))
}

/// What of a profile is for SYSTEM and administrators.
pub struct Private {
    /// All of [`FOLDERS`], whether they are there or not.
    pub folders: Vec<PathBuf>,
    /// The private files there are.
    pub files: Vec<PathBuf>,
    /// The older and unfinished profiles beside it, which hold the same.
    pub previous: Vec<PathBuf>,
    /// Private files under names of their own, whether they are there or not.
    pub named: Vec<PathBuf>,
    profile: PathBuf,
}
impl Private {
    /// `named`: what the settings call the paired devices, the sign-in and the key.
    pub fn of(profile: &Path, named: Vec<PathBuf>) -> Self {
        let entries = |folder: &Path| -> Vec<PathBuf> {
            std::fs::read_dir(folder)
                .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
                .unwrap_or_default()
        };
        let mut files = entries(profile);
        files.retain(|file| is_private(file));
        let folders: Vec<PathBuf> = FOLDERS.map(|folder| profile.join(folder)).into();
        for own in &named {
            let (Some(folder), Some(name)) = (own.parent(), own.file_name()) else {
                continue;
            };
            let name = name.to_string_lossy();
            for file in entries(folder) {
                // Private with the folder it is in already.
                let covered = folders.iter().any(|folder| file.starts_with(folder));
                if !covered && stands_for(&file, &name) && !files.contains(&file) {
                    files.push(file);
                }
            }
        }
        let mut previous = profile.parent().map(entries).unwrap_or_default();
        previous.retain(|folder| is_previous(folder, profile));
        Self {
            folders,
            files,
            previous,
            named,
            profile: profile.to_owned(),
        }
    }

    /// Whether `path` is one of these files by its name, also one that wasn't there yet.
    pub fn keeps(&self, path: &Path) -> bool {
        path.parent() == Some(&self.profile) && is_private(path)
            || self.named.iter().any(|own| {
                own.parent() == path.parent()
                    && own
                        .file_name()
                        .is_some_and(|name| stands_for(path, &name.to_string_lossy()))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profiles_private_files_and_older_profiles_are_found() {
        let root = std::env::temp_dir().join(format!("rl-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = root.join("config");
        for folder in ["config/logs", "config.previous-1766361600-0", "nvidia"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in [
            "apps.json",
            "port.conf",
            "sunshine.conf",
            "sunshine_state.json",
            ".sunshine_state.json.2f1c.tmp",
        ] {
            std::fs::write(profile.join(file), b"{}").unwrap();
        }
        let mut private = Private::of(&profile, Vec::new());
        private.files.sort();
        for file in [
            "keys/host.pem",
            "devices.json",
            "devices.json.bad.17",
            "devices.jsonl",
        ] {
            let file = profile.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"{}").unwrap();
        }
        let named = ["keys/host.pem", "Devices.json", "credentials/own.pem"];
        let mut own = Private::of(&profile, named.map(|file| profile.join(file)).into());
        own.files.retain(|file| !private.files.contains(file));
        own.files.sort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            own.files,
            ["devices.json", "devices.json.bad.17", "keys/host.pem"].map(|file| profile.join(file))
        );
        // By name, also one the host saves only now.
        for (file, kept) in [
            (".devices.json.2f1c.tmp", true),
            ("keys/.host.pem.2f1c.tmp", true),
            ("sunshine_state.json", true),
            ("devices.jsonl", false),
            ("keys/devices.json", false),
            ("keys/sunshine.conf", false),
        ] {
            assert_eq!(own.keeps(&profile.join(file)), kept, "{file}");
        }
        assert_eq!(
            private.folders,
            ["credentials", "networks", "backups", "crashes"].map(|folder| profile.join(folder))
        );
        assert_eq!(
            private.files,
            [
                ".sunshine_state.json.2f1c.tmp",
                "sunshine.conf",
                "sunshine_state.json"
            ]
            .map(|file| profile.join(file))
        );
        assert_eq!(
            private.previous,
            [root.join("config.previous-1766361600-0")]
        );
    }

    #[test]
    fn settings_state_copies_and_files_being_written_are_private() {
        for name in [
            "sunshine.conf",
            "sunshine.conf.bak",
            ".sunshine.conf.2f1c.tmp",
            "sunshine_state.json",
            "Sunshine_State.json",
            "sunshine_credentials.json",
            "vibeshine_state.json",
            "sunshine_state.json.bad.1766361600000",
            ".sunshine_state.json.2f1c.tmp",
            "work-windows-changes.json",
            ".work-windows-changes.json.2f1c.tmp",
            "hooks.json",
            "workstation-accounts.json",
        ] {
            assert!(is_private(&Path::new("config").join(name)), "{name}");
        }
        for name in [
            "port.conf",
            "apps.json",
            "sunshine_state.jsonl",
            "my-sunshine_state.json",
            ".apps.json.2f1c.tmp",
        ] {
            assert!(!is_private(&Path::new("config").join(name)), "{name}");
        }
    }

    #[test]
    fn an_older_profile_is_known_by_its_name() {
        let current = Path::new("Butterpollo").join("config");
        let beside = |name: &str| current.with_file_name(name);
        assert!(is_previous(
            &beside("config.previous-1766361600-0"),
            &current
        ));
        assert!(is_previous(&beside(".butterpollo-import-2f1c"), &current));
        for name in ["config", "nvidia", "config.previous", "other.previous-1-0"] {
            assert!(!is_previous(&beside(name), &current), "{name}");
        }
    }
}
