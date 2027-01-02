//! Local launcher discovery. Scanning never starts a launcher or changes its files.
//!
//! Steam keeps its own records. Epic and GOG games are the ones Heroic installed. Folders of
//! games and ROMs are scanned alongside Lutris, Bottles, itch.io, Flatpak exports and the
//! desktop's application menu.
mod emulators;
mod flatpak;
mod itch;
mod launch;
mod lutris;
mod menu;
mod stores;
mod tracking;

pub(crate) use launch::{command, flatpak, store, target};
pub use launch::{game_folder, launch, shared};
pub use tracking::Marker;

use anyhow::{Context, Result};
use butterpollo_session::library::{self, Game, Launch, Source};
pub use butterpollo_session::library::{Discovery, SourceStatus};
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

fn bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    // Exported Flatpak entries may be symlinks. Follow those, but never block the
    // discovery worker opening a pipe in a user-writable menu or cache directory.
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("Reading {}", path.display()))?;
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file() && meta.len() <= limit,
        "Not a launcher file: {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= limit,
        "Launcher record is too large: {}",
        path.display()
    );
    Ok(bytes)
}
fn files(folder: &Path, limit: usize, errors: &mut Vec<String>) -> Vec<PathBuf> {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .take(limit)
            .filter_map(|entry| match entry {
                Ok(entry) => Some(folder.join(entry.file_name())),
                Err(error) => {
                    errors.push(format!("Reading {}: {error}", folder.display()));
                    None
                }
            })
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => {
            errors.push(format!("Reading {}: {error}", folder.display()));
            vec![]
        }
    }
}
/// An incomplete catalogue must not prune games omitted by the scan budget.
fn catalogue(folder: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    const LIMIT: usize = 10_000;
    let mut entries = files(folder, LIMIT + 1, errors);
    if entries.len() > LIMIT {
        entries.truncate(LIMIT);
        errors.push(format!(
            "Only the first {LIMIT} entries of {} were read",
            folder.display()
        ));
    }
    entries
}
/// Whether a file in a game's folder is a program Linux starts.
fn runs(name: &str, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let library = name.contains(".so.")
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            ["so", "exe", "dll"]
                .iter()
                .any(|skip| ext.eq_ignore_ascii_case(skip))
        });
    metadata.permissions().mode() & 0o100 != 0 && !library
}

const FOLDERS: library::FolderScan = library::FolderScan {
    files,
    fs_path: |path| std::borrow::Cow::Borrowed(path),
    hidden_folder,
    runs,
    game_limit: 2000,
    rom_limit: 10_000,
};

/// Why a configured game folder cannot be read, if it cannot.
fn unreadable_root(root: &Path) -> Option<String> {
    let shown = root.display();
    if !root.is_absolute() {
        return Some(format!("The game folder {shown} is not a full path."));
    }
    let os_root = root;
    if os_root.is_dir() {
        return None;
    }
    if os_root.exists() {
        return Some(format!("The game folder {shown} is a file, not a folder."));
    }
    Some(format!("The game folder {shown} does not exist."))
}
/// Folders a folder of games holds that are not games.
fn hidden_folder(folder: &Path) -> bool {
    folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(['$', '.']))
}

fn roms(settings: &library::Settings, games: &mut Vec<Game>, errors: &mut Vec<String>) {
    for profile in &settings.rom_profiles {
        if let Some(error) = unreadable_root(&profile.rom_dir) {
            errors.push(format!("{}: {error}", profile.name));
            continue;
        }
        let emulator_available = profile.emulator.is_absolute()
            && profile
                .emulator
                .to_str()
                .and_then(crate::process::find_program)
                .is_some();
        FOLDERS.roms(profile, emulator_available, games, errors);
    }
}

/// One game per subfolder of the configured game folders. A folder that is missing is an
/// error of its own; the other folders are still read.
fn local(settings: &library::Settings, games: &mut Vec<Game>, errors: &mut Vec<String>) {
    for root in &settings.local_folders {
        if let Some(error) = unreadable_root(root) {
            errors.push(error);
            continue;
        }
        for folder in catalogue(root, errors) {
            let game = FOLDERS.local_game(settings, &folder, errors);
            games.extend(game.and_then(Game::installed_with_cover));
        }
    }
}

/// Runs `work` at the lowest CPU and disk priority, so reading a library's files never competes
/// with a running stream. Hold no lock in it.
pub fn in_background<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let thread = scope.spawn(|| {
            // An ordinary user cannot raise a thread's priority again, so the work gets a
            // thread of its own.
            // SAFETY: acts on this thread by its id and takes no pointers.
            unsafe {
                let thread = libc::syscall(libc::SYS_gettid) as libc::id_t;
                libc::setpriority(libc::PRIO_PROCESS, thread, 19);
                const IOPRIO_CLASS_IDLE: libc::c_long = 3 << 13;
                libc::syscall(libc::SYS_ioprio_set, 1, 0, IOPRIO_CLASS_IDLE);
            }
            work()
        });
        thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn steam(include_shortcuts: bool, games: &mut Vec<Game>) -> bool {
    let roots = crate::steam::roots();
    let discovery = butterpollo_session::steam::discover_checked_with(&roots, include_shortcuts);
    for game in discovery.games {
        if !butterpollo_session::steam::importable(&game, false) {
            continue;
        }
        let mut entry = Game::new(
            Source::Steam,
            game.appid.to_string(),
            game.name.clone(),
            Path::new(&game.install_dir),
            Some(Launch::Uri {
                uri: butterpollo_session::steam::launch_uri(&game),
            }),
        );
        entry.cover = game.artwork().map(Path::to_path_buf);
        games.extend(entry.installed_with_cover());
    }
    !roots.is_empty()
}

/// Heroic's settings folders: a package's, then the Flatpak's.
fn heroic() -> Vec<PathBuf> {
    let Some(home) = std::env::home_dir() else {
        return vec![];
    };
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    [
        config.join("heroic"),
        home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"),
    ]
    .into_iter()
    .filter(|folder| folder.is_dir())
    .collect()
}
fn json(path: &Path) -> Result<Option<Value>> {
    // Only a file that is not there means no games; one that cannot be looked at is an error.
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("Reading {}", path.display())),
    }
    serde_json::from_slice(&bytes(path, 16 * 1024 * 1024)?)
        .map(Some)
        .with_context(|| format!("Reading {}", path.display()))
}
/// The titles and square covers Heroic keeps of a store's library, by the store's game id.
fn titles(path: &Path) -> std::collections::BTreeMap<String, (String, Option<String>)> {
    let library = json(path).ok().flatten().unwrap_or_default();
    let games = library["library"]
        .as_array()
        .or_else(|| library["games"].as_array());
    games
        .into_iter()
        .flatten()
        .filter_map(|game| {
            let cover = game["art_square"]
                .as_str()
                .filter(|url| url.starts_with("https://"));
            Some((
                game["app_name"].as_str()?.to_owned(),
                (game["title"].as_str()?.to_owned(), cover.map(str::to_owned)),
            ))
        })
        .collect()
}
fn heroic_game(
    source: Source,
    runner: &str,
    id: &str,
    title: Option<&str>,
    folder: &str,
    known: &std::collections::BTreeMap<String, (String, Option<String>)>,
) -> Option<Game> {
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if id.is_empty() || !id.chars().all(safe) {
        return None;
    }
    let known = known.get(id);
    let title = title.or_else(|| known.map(|(title, _)| title.as_str()))?;
    let mut game = Game::new(
        source,
        id.to_owned(),
        title.to_owned(),
        Path::new(folder),
        Some(Launch::Uri {
            uri: format!("heroic://launch/{runner}/{id}"),
        }),
    );
    game.cover_url = known.and_then(|(_, cover)| cover.clone());
    Some(game)
}
fn epic(folder: &Path) -> Result<Vec<Game>> {
    let installed = folder.join("legendaryConfig/legendary/installed.json");
    let Some(installed) = json(&installed)? else {
        return Ok(vec![]);
    };
    let known = titles(&folder.join("store_cache/legendary_library.json"));
    Ok(installed
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, game)| game["is_dlc"] != true)
        .filter_map(|(id, game)| {
            let folder = game["install_path"].as_str()?;
            heroic_game(
                Source::Epic,
                "legendary",
                id,
                game["title"].as_str(),
                folder,
                &known,
            )
        })
        .collect())
}
fn gog(folder: &Path) -> Result<Vec<Game>> {
    let Some(installed) = json(&folder.join("gog_store/installed.json"))? else {
        return Ok(vec![]);
    };
    let known = titles(&folder.join("store_cache/gog_library.json"));
    Ok(installed["installed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|game| game["is_dlc"] != true)
        .filter_map(|game| {
            let (id, folder) = (game["appName"].as_str()?, game["install_path"].as_str()?);
            heroic_game(Source::Gog, "gog", id, None, folder, &known)
        })
        .collect())
}

pub fn discover(settings: &library::Settings) -> Discovery {
    let heroic = heroic();
    Discovery::scan(settings, |status, games| {
        let source = status.source;
        let errors = &mut status.errors;
        match source {
            Source::Steam => steam(settings.steam_include_shortcuts, games),
            Source::Epic | Source::Gog => {
                for folder in &heroic {
                    let found = if source == Source::Epic {
                        epic(folder)
                    } else {
                        gog(folder)
                    };
                    match found {
                        Ok(found) => {
                            games.extend(found.into_iter().filter_map(Game::installed_with_cover));
                        }
                        Err(error) => errors.push(format!("{error:#}")),
                    }
                }
                !heroic.is_empty()
            }
            Source::Local => {
                local(settings, games, errors);
                lutris::discover(games, errors);
                stores::discover(games, errors);
                if settings.emulators_and_itch {
                    itch::discover(games, errors);
                }
                // User XDG_DATA_HOME desktop overrides take precedence over Flatpak exports.
                menu::discover_user(games, errors);
                flatpak::discover(games, errors);
                menu::discover_system(games, errors);
                true
            }
            Source::Rom => {
                roms(settings, games, errors);
                true
            }
            Source::Emulator => {
                emulators::discover(games, errors);
                true
            }
            // Wine launchers are catalogued by their front ends under local games.
            Source::Battlenet | Source::Ea | Source::Ubisoft | Source::Microsoft => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_programs_and_literal_rom_files_do_not_claim_shared_directories() {
        let game = library::local(
            Path::new("/Games/Orbit"),
            &[library::Program {
                path: "Orbit.x86_64".into(),
                size: 10,
            }],
        )
        .unwrap();
        assert_eq!(
            game.launch.unwrap().command(),
            "\"/Games/Orbit/Orbit.x86_64\""
        );
        let rom = "/Games/One's $game (US).rom";
        let action = Launch::Program {
            program: "/usr/bin/emu".into(),
            arguments: library::format_args("--play {rom}", Path::new(rom)).unwrap(),
        };
        assert_eq!(command(&action, false).unwrap().1, ["--play", rom]);
        assert!(!shared(&action) && game_folder("/usr/bin").is_none());
    }

    /// The games of a list or a ROM that cannot be looked at are not gone.
    #[test]
    fn what_cannot_be_read_is_an_error_not_an_empty_library() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("roms");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("Game.rom"), b"rom").unwrap();
        std::fs::write(folder.join("installed.json"), b"{}").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        // Listed, but nothing in it can be looked at.
        mode(0o400);
        if std::fs::metadata(folder.join("Game.rom")).is_ok() {
            // Root reads it all the same.
            mode(0o700);
            return;
        }
        let settings = library::Settings {
            rom_profiles: vec![library::RomProfile {
                id: "any".into(),
                name: "Any".into(),
                emulator: "/bin/true".into(),
                args: "{rom}".into(),
                rom_dir: folder.clone(),
                extensions: vec![".rom".into()],
                recursive: false,
            }],
            ..Default::default()
        };
        let (mut games, mut errors) = (vec![], vec![]);
        roms(&settings, &mut games, &mut errors);
        let list = json(&folder.join("installed.json"));
        mode(0o700);
        assert!(games.is_empty());
        assert!(
            errors
                .iter()
                .any(|error| error.contains("could not be read")),
            "{errors:?}"
        );
        assert!(list.is_err());
    }

    #[test]
    fn heroic_lists_epic_and_gog_games() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "legendaryConfig/legendary/installed.json",
            r#"{"Abc":{"title":"One","install_path":"/g/One","is_dlc":false},"D":{"title":"DLC","install_path":"/g/One","is_dlc":true}}"#,
        );
        write(
            "gog_store/installed.json",
            r#"{"installed":[{"appName":"12","install_path":"/g/Two"}]}"#,
        );
        write(
            "store_cache/gog_library.json",
            r#"{"games":[{"app_name":"12","title":"Two","art_square":"https://x/y.jpg"}]}"#,
        );
        let epic = epic(dir.path()).unwrap();
        assert_eq!((epic.len(), epic[0].name.as_str()), (1, "One"));
        let gog = gog(dir.path()).unwrap();
        assert_eq!(gog[0].name, "Two");
        assert_eq!(gog[0].cover_url.as_deref(), Some("https://x/y.jpg"));
    }
}
