//! Local game folder executable heuristics and final library scan deduplication.
use super::{Game, Launch, Source, containing_folders, file_name_of, folder_key, name_key};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// A program below a game folder: its path relative to the folder, and its size.
pub struct Program {
    pub path: PathBuf,
    pub size: u64,
}
/// Folders below a game folder that never hold the game's own program.
pub const LOCAL_SKIPPED_FOLDERS: [&str; 16] = [
    "_commonredist",
    "commonredist",
    "redist",
    "redistributables",
    "_redist",
    "__installer",
    "installer",
    "installers",
    "directx",
    "dotnet",
    "vcredist",
    "prereqs",
    "support",
    "easyanticheat",
    "battleye",
    "crashreporter",
];
/// Whether a program (by file name) is part of a game's install, not the game: setup,
/// uninstallers, redistributables, crash reporters, updaters and anti-cheat services.
/// Split a filename stem into lowercase word tokens on separators and CamelCase
/// boundaries so e.g. `"patcher"` matches `"GamePatcher.exe"` without
/// falsely hiding `"dispatcher.exe"`.
fn filename_tokens(stem: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = stem.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        let boundary = i > 0
            && c.is_ascii_uppercase()
            && (chars[i - 1].is_ascii_lowercase()
                || (chars[i - 1].is_ascii_uppercase()
                    && chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())));
        if boundary && !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
        current.push(c.to_ascii_lowercase());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn helper_program(file: &str) -> bool {
    let raw = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file);
    let stem = raw.to_lowercase();
    let tokens = filename_tokens(raw);
    const TOKEN_EXACT: &[&str] = &[
        "unins",
        "uninstall",
        "uninstaller",
        "setup",
        "install",
        "installer",
        "redist",
        "directx",
        "dotnet",
        "crashhandler",
        "crashpad",
        "crashsender",
        "crashdump",
        "bugreport",
        "errorreport",
        "reporter",
        "update",
        "updater",
        "patcher",
        "prereq",
        "prereqs",
        "easyanticheat",
        "battleye",
        "uploader",
        "helper",
        "cefprocess",
        "touchup",
        "cleanup",
        "activation",
        "config",
        "eac",
        "be",
        "be_service",
        "dxsetup",
    ];
    tokens.iter().any(|token| {
        TOKEN_EXACT.contains(&token.as_str())
            || token.starts_with("unins")
            || token.ends_with("setup")
            || token.ends_with("redist")
            || token.ends_with("updater")
    }) || matches!(stem.as_str(), "be_service")
        || stem.contains("crashhandler")
        || stem.contains("easyanticheat")
        || stem.contains("cefprocess")
}
/// The game in `folder`, a subfolder of one of the configured game folders, started by
/// the program `programs` lists below it (at most two folders deep). Helpers
/// ([`helper_program`]) and anything in [`LOCAL_SKIPPED_FOLDERS`] are never it. The program
/// nearest the top wins, then one named like the folder, then the largest. The game is
/// known by its folder, so a newer program does not make it a new game.
pub fn local(folder: &Path, programs: &[Program]) -> Option<Game> {
    let name = file_name_of(&folder.file_name()?.to_string_lossy())
        .trim()
        .to_owned();
    let title = name_key(&name);
    // The Linux scanner already checked the executable bit. Native ELF binaries, scripts
    // and AppImages need not have an extension. Windows records retain the .exe check.
    let native = cfg!(any(target_os = "linux", target_os = "macos")) && folder.is_absolute();
    let program = programs
        .iter()
        .filter(|program| {
            let mut parts = program.path.components().rev();
            let file = parts.next().map(|part| part.as_os_str().to_string_lossy());
            file.is_some_and(|file| {
                (native || file.to_lowercase().ends_with(".exe")) && !helper_program(&file)
            }) && program.path.components().count() <= 3
                && parts.all(|part| {
                    matches!(part, Component::Normal(_))
                        && !LOCAL_SKIPPED_FOLDERS
                            .contains(&part.as_os_str().to_string_lossy().to_lowercase().as_str())
                })
        })
        .min_by_key(|program| {
            let stem = name_key(
                &program
                    .path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy(),
            );
            let named = stem.len() >= 3 && (title.contains(&stem) || stem.contains(&title));
            (
                program.path.components().count(),
                !named,
                std::cmp::Reverse(program.size),
                program.path.clone(),
            )
        })?;
    let program = folder.join(program.path.components().collect::<PathBuf>());
    let mut game = Game::new(
        Source::Local,
        folder_key(&folder.to_string_lossy()),
        name,
        folder,
        Some(Launch::Program {
            program: program.to_string_lossy().into_owned(),
            arguments: String::new(),
        }),
    );
    if let Some(parent) = program.parent() {
        game.working_dir = parent.into();
    }
    Some(game)
}

/// Extract the normalized ROM file key from either `Source::Rom` (`<profile>:<path>`) or
/// `Source::Emulator` (`rom:<canonical path>`).
fn rom_target_key(game: &Game) -> Option<String> {
    match game.source {
        Source::Rom => {
            let (_, path) = game.id.split_once(':')?;
            (!path.is_empty()).then(|| folder_key(path))
        }
        Source::Emulator => {
            let path = game.id.strip_prefix("rom:")?;
            (!path.is_empty()).then(|| folder_key(path))
        }
        _ => None,
    }
}

/// Merge metadata from `other` into `kept` without ever changing `kept.id` or `kept.source`.
/// When both entries belong to `Source::Emulator`, prefer a deterministic launch command so
/// discovery order cannot flip the launch target.
fn merge_duplicate(kept: &mut Game, other: Game) {
    if kept.cover.is_none() {
        kept.cover = other.cover;
    }
    if kept.cover_url.is_none() {
        kept.cover_url = other.cover_url;
    }
    kept.playtime_minutes = match (kept.playtime_minutes, other.playtime_minutes) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    kept.last_played = match (kept.last_played, other.last_played) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    // Existing library_rom_profiles entries always keep their own launch command.
    if kept.source != Source::Emulator {
        return;
    }
    let replace_launch = match (&kept.launch, &other.launch) {
        (None, Some(_)) => true,
        (Some(a), Some(b)) => b.command() < a.command(),
        _ => false,
    };
    if replace_launch {
        kept.launch = other.launch;
        kept.unavailable_reason = other.unavailable_reason;
        kept.working_dir = other.working_dir;
    }
}

/// The scan's games once every source is read, sorted by name:
/// - one entry per `(source, id)`
/// - `Source::Emulator` entries sharing a `rom:<canonical path>` ID merge without ever
///   changing the ID, and yield to an existing `Source::Rom` entry for the same file
/// - the ancestor-folder filter drops only unprefixed `Source::Local` folder-scan games whose
///   folder holds another launcher's game (never prefixed catalogues or `Source::Emulator`).
pub fn finish(mut games: Vec<Game>) -> Vec<Game> {
    let mut seen = HashSet::with_capacity(games.len());
    games.retain(|game| {
        game.source == Source::Emulator || seen.insert((game.source, game.id.clone()))
    });
    if games
        .iter()
        .any(|game| game.source == Source::Local && !super::is_prefixed_local(&game.id))
    {
        let mut launcher_folders = HashSet::new();
        for game in games
            .iter()
            .filter(|game| !matches!(game.source, Source::Local | Source::Emulator))
        {
            let path = folder_key(&game.install_dir);
            for folder in containing_folders(&path) {
                if !launcher_folders.contains(folder) {
                    launcher_folders.insert(folder.to_owned());
                }
            }
        }
        games.retain(|game| {
            game.source != Source::Local
                || super::is_prefixed_local(&game.id)
                || !launcher_folders.contains(&folder_key(&game.install_dir))
        });
    }

    // Place Source::Rom before Source::Emulator so library_rom_profiles always wins on merge.
    let mut merged: Vec<Game> = Vec::with_capacity(games.len());
    let mut by_rom: HashMap<String, usize> = HashMap::new();
    let (rom_games, rest): (Vec<_>, Vec<_>) = games
        .into_iter()
        .partition(|game| game.source == Source::Rom);
    for game in rom_games {
        if let Some(key) = rom_target_key(&game) {
            by_rom.entry(key).or_insert(merged.len());
        }
        merged.push(game);
    }
    for game in rest {
        if game.source == Source::Emulator
            && let Some(key) = rom_target_key(&game)
        {
            if let Some(&idx) = by_rom.get(&key) {
                merge_duplicate(&mut merged[idx], game);
                continue;
            }
            by_rom.insert(key, merged.len());
        }
        merged.push(game);
    }
    merged.sort_by_cached_key(|game| (game.name.to_lowercase(), game.source, game.id.clone()));
    merged
}

#[cfg(test)]
mod dedup_tests {
    use super::*;
    use crate::library::import;
    use serde_json::json;
    use std::path::Path;

    fn emu_entry(
        rom: &Path,
        program: &str,
        cover: Option<&str>,
        mins: Option<u64>,
        ts: Option<u64>,
    ) -> Game {
        let mut g = Game::new(
            Source::Emulator,
            super::super::paths::canonical_rom_id(rom),
            "Orbit".into(),
            Path::new(""),
            Some(Launch::Program {
                program: program.into(),
                arguments: String::new(),
            }),
        );
        g.cover = cover.map(PathBuf::from);
        g.playtime_minutes = mins;
        g.last_played = ts;
        g
    }

    #[test]
    fn two_roms_in_one_folder_stay_separately_importable() {
        let a = emu_entry(
            Path::new("/roms/snes/Alpha.sfc"),
            "/usr/bin/retroarch",
            None,
            None,
            None,
        );
        let b = emu_entry(
            Path::new("/roms/snes/Beta.sfc"),
            "/usr/bin/retroarch",
            None,
            None,
            None,
        );
        let games = finish(vec![a, b]);
        let mut apps = Vec::new();
        let r1 = import(
            &mut apps,
            &games,
            &[super::super::Selection {
                source: games[0].source,
                id: games[0].id.clone(),
            }],
        );
        let r2 = import(
            &mut apps,
            &games,
            &[super::super::Selection {
                source: games[1].source,
                id: games[1].id.clone(),
            }],
        );
        assert_eq!(r1[0].result, "added");
        assert_eq!(r2[0].result, "added");
        assert_eq!(apps.len(), 2);
    }

    #[test]
    fn same_rom_from_three_programs_has_stable_id_in_every_order() {
        let rom = Path::new("/roms/gc/Orbit.rvz");
        let a = emu_entry(
            rom,
            "/usr/bin/retroarch",
            Some("/thumbs/Orbit.png"),
            None,
            None,
        );
        let b = emu_entry(rom, "/usr/bin/es-de", None, Some(95), Some(1_700_000_000));
        let c = emu_entry(
            rom,
            "/usr/bin/dolphin-emu",
            None,
            Some(120),
            Some(1_800_000_000),
        );
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        let base = [a, b, c];
        let mut expected_id = None;
        let mut expected_uuid = None;
        for order in orders {
            let input = order.into_iter().map(|i| base[i].clone()).collect();
            let finished = finish(input);
            assert_eq!(finished.len(), 1);
            let game = &finished[0];
            assert_eq!(game.cover.as_deref(), Some(Path::new("/thumbs/Orbit.png")));
            assert_eq!(game.playtime_minutes, Some(120));
            assert_eq!(game.last_played, Some(1_800_000_000));
            assert_eq!(
                game.launch.as_ref().unwrap().command(),
                "\"/usr/bin/dolphin-emu\""
            );
            if let Some(id) = &expected_id {
                assert_eq!(&game.id, id);
                assert_eq!(Some(game.uuid()), expected_uuid);
            } else {
                expected_id = Some(game.id.clone());
                expected_uuid = Some(game.uuid());
            }
        }
    }

    #[test]
    fn existing_rom_profile_wins_and_doom_never_matches_steam_by_title() {
        let rom = Path::new("/roms/snes/Doom.sfc");
        let profile = Game::new(
            Source::Rom,
            format!("snes:{}", folder_key(&rom.to_string_lossy())),
            "Doom".into(),
            Path::new("/usr/bin"),
            Some(Launch::Program {
                program: "/usr/bin/snes9x".into(),
                arguments: String::new(),
            }),
        );
        let emu = emu_entry(
            rom,
            "/usr/bin/retroarch",
            Some("/thumbs/Doom.png"),
            Some(42),
            None,
        );
        let finished = finish(vec![emu, profile]);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].source, Source::Rom);
        assert!(finished[0].id.starts_with("snes:"));
        assert_eq!(
            finished[0].cover.as_deref(),
            Some(Path::new("/thumbs/Doom.png"))
        );
        assert_eq!(finished[0].playtime_minutes, Some(42));

        let steam_doom = json!({
            "uuid": "steam-doom",
            "name": "Doom",
            "steam-id": "2280",
            "launcher-source": "steam",
            "launcher-id": "2280",
        });
        let standalone = emu_entry(
            Path::new("/roms/psx/Doom.chd"),
            "/usr/bin/duckstation",
            None,
            None,
            None,
        );
        assert!(!standalone.matches(&steam_doom));
        let mut apps = vec![steam_doom];
        let res = import(
            &mut apps,
            std::slice::from_ref(&standalone),
            &[super::super::Selection {
                source: standalone.source,
                id: standalone.id.clone(),
            }],
        );
        assert_eq!(res[0].result, "added");
    }

    #[test]
    fn ancestor_filter_does_not_drop_emulator_rom_beside_store_game() {
        let steam = Game::new(
            Source::Steam,
            "100".into(),
            "Store Game".into(),
            Path::new("/games/StoreGame"),
            None,
        );
        let mut rom = emu_entry(
            Path::new("/games/Rom.iso"),
            "/usr/bin/dolphin-emu",
            None,
            None,
            None,
        );
        rom.install_dir = "/games".into();
        let finished = finish(vec![steam, rom]);
        assert_eq!(finished.len(), 2);
    }
}
