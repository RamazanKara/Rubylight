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

/// Normalized ROM/game target path carried by emulator and playlist IDs (`retroarch:<path>`,
/// `esde:<path>`, `emu:<id>:<path>`), so the same game discovered by multiple frontends collapses
/// to one entry while distinct ROM variants remain separate.
fn local_dedup_key(game: &Game) -> Option<String> {
    if game.source != Source::Local {
        return None;
    }
    if let Some(rest) = game
        .id
        .strip_prefix("retroarch:")
        .or_else(|| game.id.strip_prefix("esde:"))
    {
        return (!rest.is_empty()).then(|| format!("target:{rest}"));
    }
    if let Some(rest) = game.id.strip_prefix("emu:")
        && let Some((_, path)) = rest.split_once(':')
    {
        return (!path.is_empty()).then(|| format!("target:{path}"));
    }
    None
}

fn entry_rank(game: &Game) -> (bool, bool, bool, u64, u64) {
    (
        game.launch.is_some(),
        game.cover.is_some(),
        game.cover_url.is_some(),
        game.playtime_minutes.unwrap_or(0),
        game.last_played.unwrap_or(0),
    )
}

fn merge_duplicate(kept: &mut Game, other: Game) {
    let keep_other_launch = entry_rank(&other) > entry_rank(kept);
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
    if keep_other_launch {
        kept.id = other.id;
        kept.launch = other.launch;
        kept.unavailable_reason = other.unavailable_reason;
        kept.working_dir = other.working_dir;
    }
}

/// The scan's games once every source is read, sorted by name: one per launcher and id,
/// one entry when multiple emulator/playlist launchers point at the same game file (keeping
/// one cover and merging playtime/last-played), and no game-folder entry for a folder a launcher
/// already lists or one that holds a launcher's games (a library, not a game). A launcher's
/// folder that holds game folders (a record pointing at `D:\Games`) hides none of them.
pub fn finish(mut games: Vec<Game>) -> Vec<Game> {
    let mut seen = HashSet::with_capacity(games.len());
    games.retain(|game| seen.insert((game.source, game.id.clone())));
    if games.iter().any(|game| game.source == Source::Local) {
        let mut launcher_folders = HashSet::new();
        for game in games.iter().filter(|game| game.source != Source::Local) {
            let path = folder_key(&game.install_dir);
            for folder in containing_folders(&path) {
                if !launcher_folders.contains(folder) {
                    launcher_folders.insert(folder.to_owned());
                }
            }
        }
        games.retain(|game| {
            game.source != Source::Local
                || !launcher_folders.contains(&folder_key(&game.install_dir))
        });

        let mut merged: Vec<Game> = Vec::with_capacity(games.len());
        let mut by_target: HashMap<String, usize> = HashMap::new();
        for game in games {
            if let Some(key) = local_dedup_key(&game) {
                if let Some(&idx) = by_target.get(&key) {
                    merge_duplicate(&mut merged[idx], game);
                    continue;
                }
                by_target.insert(key, merged.len());
            }
            merged.push(game);
        }
        games = merged;
    }
    games.sort_by_cached_key(|game| (game.name.to_lowercase(), game.source, game.id.clone()));
    games
}

#[cfg(test)]
mod dedup_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn same_rom_from_multiple_launchers_merges_once_with_one_cover() {
        let rom = Path::new("/roms/gc/Orbit.rvz");
        let key = folder_key(&rom.to_string_lossy());
        let mut retro = Game::new(
            Source::Local,
            format!("retroarch:{key}"),
            "Orbit".into(),
            Path::new("/roms/gc"),
            Some(Launch::Program {
                program: "/usr/bin/retroarch".into(),
                arguments: String::new(),
            }),
        );
        retro.cover = Some(PathBuf::from("/thumbs/Orbit.png"));
        let mut esde = Game::new(
            Source::Local,
            format!("esde:{key}"),
            "Orbit".into(),
            Path::new("/roms/gc"),
            None,
        );
        esde.playtime_minutes = Some(95);
        esde.last_played = Some(1_700_000_000);
        let dolphin = Game::new(
            Source::Local,
            format!("emu:dolphin:{key}"),
            "Orbit".into(),
            Path::new("/roms/gc"),
            Some(Launch::Program {
                program: "/usr/bin/dolphin-emu".into(),
                arguments: String::new(),
            }),
        );
        let variant = Game::new(
            Source::Local,
            format!("retroarch:{}", folder_key("/roms/gc/Orbit (Europe).rvz")),
            "Orbit".into(),
            Path::new("/roms/gc"),
            None,
        );
        let finished = finish(vec![dolphin, esde, retro, variant]);
        assert_eq!(finished.len(), 2);
        let merged = finished.iter().find(|g| g.launch.is_some()).unwrap();
        assert_eq!(merged.cover.as_deref(), Some(Path::new("/thumbs/Orbit.png")));
        assert_eq!(merged.playtime_minutes, Some(95));
        assert_eq!(merged.last_played, Some(1_700_000_000));
    }
}
