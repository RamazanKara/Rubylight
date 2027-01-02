//! RetroArch `.lpl` JSON playlist reader (shared between Linux and Windows hosts).
//!
//! Reads playlists strictly read-only, verifies ROM files and core paths exist on disk,
//! resolves local thumbnails (`Named_Boxarts`, `Named_Snaps`, `Named_Titles`) and never
//! downloads artwork or cores.
use super::{Game, Launch, Source, folder_key, paths, quote_win_arg};
use anyhow::Result;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum entries accepted across a RetroArch playlist scan.
pub const MAX_PLAYLIST_GAMES: usize = 20_000;
const MAX_PLAYLIST_FILES: usize = 256;
const MAX_PLAYLIST_BYTES: u64 = 16 * 1024 * 1024;
const THUMB_KINDS: [&str; 3] = ["Named_Boxarts", "Named_Titles", "Named_Snaps"];
const THUMB_EXTS: [&str; 3] = ["png", "jpg", "jpeg"];
const FLATPAK_ID: &str = "org.libretro.RetroArch";

#[derive(Deserialize)]
struct Playlist {
    #[serde(default)]
    default_core_path: String,
    #[serde(default)]
    items: Vec<PlaylistItem>,
}

#[derive(Deserialize)]
struct PlaylistItem {
    #[serde(default)]
    path: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    core_path: String,
    #[serde(default)]
    db_name: String,
}

/// Quote one CLI argument for the target OS without shell expansion.
pub(super) fn quote_arg(value: &str) -> String {
    if cfg!(windows) {
        quote_win_arg(value)
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Strip RetroArch's `#inner` archive member suffix when locating the underlying ROM file.
fn rom_file_path(raw: &str) -> Option<&str> {
    let base = raw.split('#').next()?.trim();
    paths::is_safe_abs_path(Path::new(base)).then_some(base)
}

/// Sanitize a RetroArch thumbnail name the same way RetroArch maps labels to filenames.
fn thumbnail_stem(label: &str) -> String {
    label
        .chars()
        .map(|c| match c {
            '&' | '*' | '/' | ':' | '`' | '<' | '>' | '?' | '\\' | '|' | '"' => '_',
            _ => c,
        })
        .collect()
}

fn find_thumbnail(thumbnails_root: &Path, playlist_name: &str, label: &str) -> Option<PathBuf> {
    if playlist_name.is_empty()
        || label.is_empty()
        || playlist_name.contains(['/', '\\', '\0'])
        || playlist_name == ".."
    {
        return None;
    }
    let system_dir = thumbnails_root.join(playlist_name);
    if !system_dir.is_dir() {
        return None;
    }
    let stem = thumbnail_stem(label);
    for kind in THUMB_KINDS {
        let dir = system_dir.join(kind);
        for ext in THUMB_EXTS {
            let candidate = dir.join(format!("{stem}.{ext}"));
            if let Some(verified) = paths::checked_file_within(&candidate, &[&system_dir]) {
                return Some(verified);
            }
        }
    }
    None
}

fn is_core_library(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["so", "dll", "dylib"]
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn choose_core(item_core: &str, default_core: &str, core_dirs: &[PathBuf]) -> Option<PathBuf> {
    let allowed: Vec<&Path> = core_dirs.iter().map(PathBuf::as_path).collect();
    if allowed.is_empty() {
        return None;
    }
    [item_core, default_core].into_iter().find_map(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("detect") {
            return None;
        }
        let path = Path::new(trimmed);
        if !is_core_library(path) {
            return None;
        }
        paths::checked_file_within(path, &allowed)
    })
}

/// Parse one RetroArch `.lpl` JSON playlist into [`Game`] entries.
pub fn parse_playlist(
    bytes: &[u8],
    playlist_name: &str,
    retroarch_exe: Option<&Path>,
    flatpak_bin: Option<&Path>,
    core_dirs: &[PathBuf],
    thumbnails_root: Option<&Path>,
    remaining: usize,
) -> Result<(Vec<Game>, bool)> {
    let playlist: Playlist = serde_json::from_slice(bytes)?;
    let exe = retroarch_exe.filter(|path| paths::is_safe_abs_path(path) && path.is_file());
    let flatpak = flatpak_bin.filter(|path| paths::is_safe_abs_path(path) && path.is_file());
    let mut games = Vec::new();
    let mut truncated = false;
    for item in playlist.items {
        if games.len() >= remaining {
            truncated = true;
            break;
        }
        let Some(rom_str) = rom_file_path(&item.path) else {
            continue;
        };
        let Some(rom_path) = paths::checked_local_file(Path::new(rom_str)) else {
            continue;
        };
        let name = {
            let label = item.label.trim();
            if !label.is_empty() && !label.chars().any(char::is_control) {
                label.to_owned()
            } else {
                rom_path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }
        };
        if name.is_empty() {
            continue;
        }
        let core = choose_core(&item.core_path, &playlist.default_core_path, core_dirs);
        let launch = match core.as_deref() {
            Some(core) if exe.is_some() => Some(Launch::Program {
                program: exe.unwrap().to_string_lossy().into_owned(),
                arguments: format!(
                    "-L {} {}",
                    quote_arg(&core.to_string_lossy()),
                    quote_arg(rom_str)
                ),
            }),
            Some(core) if flatpak.is_some() => Some(Launch::Program {
                program: flatpak.unwrap().to_string_lossy().into_owned(),
                arguments: format!(
                    "run {FLATPAK_ID} -L {} {}",
                    quote_arg(&core.to_string_lossy()),
                    quote_arg(rom_str)
                ),
            }),
            _ => None,
        };
        let mut game = Game::new(
            Source::Emulator,
            paths::canonical_rom_id(&rom_path),
            name.clone(),
            Path::new(""),
            launch,
        );
        game.working_dir = rom_path.parent().unwrap_or(Path::new("")).to_path_buf();
        let db = item
            .db_name
            .trim()
            .strip_suffix(".lpl")
            .unwrap_or(playlist_name);
        if let Some(thumbs) = thumbnails_root {
            game.cover = find_thumbnail(thumbs, db, &name);
        }
        games.push(game);
    }
    Ok((games, truncated))
}

/// Scan one or more RetroArch `playlists` directories read-only.
pub fn scan_playlists(
    playlist_dirs: &[PathBuf],
    retroarch_exe: Option<&Path>,
    flatpak_bin: Option<&Path>,
    core_dirs: &[PathBuf],
    thumbnails_root: Option<&Path>,
    games: &mut Vec<Game>,
    errors: &mut Vec<String>,
) {
    let mut seen_dirs = HashSet::new();
    let mut added = 0usize;
    for dir in playlist_dirs {
        if !paths::is_safe_abs_path(dir)
            || !dir.is_dir()
            || !seen_dirs.insert(folder_key(&dir.to_string_lossy()))
        {
            continue;
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                errors.push(format!("Reading {}: {error}", dir.display()));
                continue;
            }
        };
        let mut paths_list: Vec<PathBuf> = entries
            .take(MAX_PLAYLIST_FILES + 1)
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lpl"))
            })
            .collect();
        if paths_list.len() > MAX_PLAYLIST_FILES {
            paths_list.truncate(MAX_PLAYLIST_FILES);
            errors.push(format!(
                "Only the first {MAX_PLAYLIST_FILES} RetroArch playlists in {} were read",
                dir.display()
            ));
        }
        paths_list.sort();
        for path in paths_list {
            if added >= MAX_PLAYLIST_GAMES {
                errors.push(format!(
                    "Only the first {MAX_PLAYLIST_GAMES} RetroArch games were read"
                ));
                return;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_PLAYLIST_BYTES {
                continue;
            }
            let mut buf = Vec::with_capacity(meta.len().min(MAX_PLAYLIST_BYTES) as usize);
            if std::fs::File::open(&path)
                .and_then(|f| f.take(MAX_PLAYLIST_BYTES + 1).read_to_end(&mut buf))
                .is_err()
                || buf.len() as u64 > MAX_PLAYLIST_BYTES
            {
                errors.push(format!("Reading {}: failed", path.display()));
                continue;
            }
            let playlist_name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            match parse_playlist(
                &buf,
                &playlist_name,
                retroarch_exe,
                flatpak_bin,
                core_dirs,
                thumbnails_root,
                MAX_PLAYLIST_GAMES - added,
            ) {
                Ok((found, truncated)) => {
                    added += found.len();
                    games.extend(found);
                    if truncated {
                        errors.push(format!(
                            "Only the first {MAX_PLAYLIST_GAMES} RetroArch games were read"
                        ));
                        return;
                    }
                }
                Err(error) => errors.push(format!("Reading {}: {error}", path.display())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_LPL: &str =
        include_str!("fixtures/retroarch/Nintendo - Super Nintendo Entertainment System.lpl");

    fn json_path_escape(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "\\\\")
    }

    #[test]
    fn parses_recorded_lpl_with_cores_archives_and_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let rom_dir = dir.path().join("roms");
        let core_dir = dir.path().join("cores");
        let thumbs = dir.path().join("thumbnails");
        let boxart = thumbs
            .join("Nintendo - Super Nintendo Entertainment System/Named_Boxarts/Chrono Sample.png");
        let exe = dir.path().join("retroarch");
        std::fs::create_dir_all(&rom_dir).unwrap();
        std::fs::create_dir_all(&core_dir).unwrap();
        std::fs::create_dir_all(boxart.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"bin").unwrap();
        std::fs::write(core_dir.join("snes9x_libretro.so"), b"so").unwrap();
        std::fs::write(core_dir.join("bsnes_libretro.so"), b"so").unwrap();
        std::fs::write(rom_dir.join("Chrono Sample (USA).sfc"), b"rom").unwrap();
        std::fs::write(rom_dir.join("Mega Sample (World).zip"), b"zip").unwrap();
        std::fs::write(&boxart, b"png").unwrap();

        let text = SAMPLE_LPL
            .replace("__ROM_DIR__", &json_path_escape(&rom_dir))
            .replace("__CORE_DIR__", &json_path_escape(&core_dir));
        let (games, truncated) = parse_playlist(
            text.as_bytes(),
            "Nintendo - Super Nintendo Entertainment System",
            Some(&exe),
            None,
            &[core_dir],
            Some(&thumbs),
            MAX_PLAYLIST_GAMES,
        )
        .unwrap();
        assert!(!truncated);
        // Missing Game and ../escape.sfc are skipped.
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].source, Source::Emulator);
        assert!(games[0].id.starts_with("rom:"));
        assert!(games[0].install_dir.is_empty());
        assert_eq!(games[0].name, "Chrono Sample");
        assert_eq!(
            games[0].cover,
            Some(paths::clean_canonical(
                std::fs::canonicalize(&boxart).unwrap()
            ))
        );
        let Some(Launch::Program { program, arguments }) = &games[0].launch else {
            panic!("expected launch command");
        };
        assert_eq!(program, &exe.to_string_lossy());
        assert!(arguments.contains("-L "));
        assert!(arguments.contains("snes9x_libretro.so"));
        assert!(arguments.contains("Chrono Sample (USA).sfc"));

        assert_eq!(games[1].name, "Mega Sample");
        let Some(Launch::Program { arguments, .. }) = &games[1].launch else {
            panic!("expected launch command");
        };
        assert!(arguments.contains("bsnes_libretro.so"));
        assert!(arguments.contains("Mega Sample (World).zip"));
    }

    #[test]
    fn rejects_core_outside_core_dirs_and_unc_paths() {
        let dir = tempfile::tempdir().unwrap();
        let allowed = dir.path().join("cores");
        let outside = dir.path().join("evil");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let evil_core = outside.join("evil_libretro.so");
        std::fs::write(&evil_core, b"so").unwrap();
        assert!(
            choose_core(
                &evil_core.to_string_lossy(),
                "",
                std::slice::from_ref(&allowed)
            )
            .is_none()
        );
        assert!(choose_core(r"\\attacker\share\evil.dll", "", &[allowed]).is_none());
        assert!(rom_file_path(r"\\attacker\share\rom.sfc").is_none());
        assert!(rom_file_path("/roms/bad\nname.sfc").is_none());
    }
}
