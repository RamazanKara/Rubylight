//! ES-DE and EmulationStation `gamelist.xml` reader (shared between Linux and Windows hosts).
//!
//! Reads game names, existing local artwork (`<image>`, `<thumbnail>`, or EmuDeck
//! `downloaded_media/<system>/covers`), `<lastplayed>` (`YYYYMMDDTHHMMSS`) and `<gametime>`
//! (seconds converted to minutes). Read-only; never downloads metadata or artwork.
use super::{Game, Launch, Source, itch_parse::days_from_civil, paths};
use anyhow::Result;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum entries accepted across an ES-DE / EmulationStation scan.
pub const MAX_ESDE_GAMES: usize = 20_000;
const MAX_XML_BYTES: u64 = 32 * 1024 * 1024;
const COVER_EXTS: [&str; 3] = ["png", "jpg", "jpeg"];

#[derive(Default, Deserialize)]
struct GameList {
    #[serde(rename = "game", default)]
    games: Vec<XmlGame>,
}

#[derive(Default, Deserialize)]
struct XmlGame {
    #[serde(default)]
    path: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    thumbnail: String,
    #[serde(rename = "lastplayed", default)]
    last_played: String,
    #[serde(rename = "gametime", default)]
    game_time: String,
    #[serde(default)]
    hidden: String,
}

/// Parse an EmulationStation compact timestamp (`YYYYMMDDTHHMMSS`).
pub fn parse_es_timestamp(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if text.len() < 15 || text.as_bytes()[8] != b'T' {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[4..6].parse().ok()?;
    let day: i64 = text[6..8].parse().ok()?;
    let hour: i64 = text[9..11].parse().ok()?;
    let min: i64 = text[11..13].parse().ok()?;
    let sec: i64 = text[13..15].parse().ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&min) || !(0..61).contains(&sec) {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let total = days * 86_400 + hour * 3600 + min * 60 + sec;
    (total > 0).then_some(total as u64)
}

/// Resolve a relative `./file` entry inside `base_dir` (or an absolute path strictly inside
/// `allowed_roots`), refusing `..` traversal, control characters, UNC paths and escaping links.
fn resolve_entry_path(base_dir: &Path, raw: &str, allowed_roots: &[&Path]) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if paths::has_forbidden_chars(trimmed) {
        return None;
    }
    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else if paths::is_safe_rel_path(trimmed) {
        base_dir.join(candidate)
    } else {
        return None;
    };
    paths::checked_file_within(&joined, allowed_roots)
}

fn find_esde_cover(
    media_root: Option<&Path>,
    system: &str,
    rom_path: &Path,
    gamelist_dir: &Path,
    image: &str,
    thumbnail: &str,
) -> Option<PathBuf> {
    let mut allowed = vec![gamelist_dir];
    if let Some(media) = media_root {
        allowed.push(media);
    }
    for raw in [image, thumbnail] {
        if let Some(path) = resolve_entry_path(gamelist_dir, raw, &allowed) {
            return Some(path);
        }
    }
    let media = media_root?;
    if system.is_empty() || system.contains(['/', '\\', '\0']) || system == ".." {
        return None;
    }
    let stem = rom_path.file_stem()?.to_string_lossy();
    let system_media = media.join(system);
    for kind in ["covers", "miximages", "screenshots"] {
        let dir = system_media.join(kind);
        for ext in COVER_EXTS {
            let candidate = dir.join(format!("{stem}.{ext}"));
            if let Some(verified) = paths::checked_file_within(&candidate, &[&system_media]) {
                return Some(verified);
            }
        }
    }
    None
}

/// Parse one `gamelist.xml` file into [`Game`] entries.
///
/// `resolve_launch` optionally builds a [`Launch`] action for `(system, rom_path)` from
/// whichever installed emulator handles that system.
pub fn parse_gamelist(
    bytes: &[u8],
    system: &str,
    gamelist_dir: &Path,
    media_root: Option<&Path>,
    remaining: usize,
    mut resolve_launch: impl FnMut(&str, &Path) -> Option<Launch>,
) -> Result<(Vec<Game>, bool)> {
    let text = std::str::from_utf8(bytes)?;
    let list: GameList = quick_xml::de::from_str(text.trim_start_matches('\u{feff}'))?;
    let mut games = Vec::new();
    let mut truncated = false;

    for item in list.games {
        if item.hidden.trim().eq_ignore_ascii_case("true") {
            continue;
        }
        if games.len() >= remaining {
            truncated = true;
            break;
        }
        let Some(rom_path) = resolve_entry_path(gamelist_dir, &item.path, &[gamelist_dir]) else {
            continue;
        };
        let title = if !item.name.trim().is_empty() && !item.name.chars().any(char::is_control) {
            item.name.trim().to_owned()
        } else {
            rom_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if title.is_empty() {
            continue;
        }
        let launch = resolve_launch(system, &rom_path);
        let mut game = Game::new(
            Source::Emulator,
            paths::canonical_rom_id(&rom_path),
            title,
            Path::new(""),
            launch,
        );
        game.working_dir = rom_path.parent().unwrap_or(Path::new("")).to_path_buf();
        game.cover = find_esde_cover(
            media_root,
            system,
            &rom_path,
            gamelist_dir,
            &item.image,
            &item.thumbnail,
        );
        game.last_played = parse_es_timestamp(&item.last_played);
        game.playtime_minutes = item
            .game_time
            .trim()
            .parse::<i64>()
            .ok()
            .and_then(super::itch_parse::seconds_to_minutes);
        games.push(game);
    }
    Ok((games, truncated))
}

/// Scan ES-DE / EmulationStation `gamelists/<system>/gamelist.xml` trees read-only.
pub fn scan_gamelists(
    gamelist_roots: &[PathBuf],
    rom_roots: &[PathBuf],
    media_root: Option<&Path>,
    games: &mut Vec<Game>,
    errors: &mut Vec<String>,
    mut resolve_launch: impl FnMut(&str, &Path) -> Option<Launch>,
) {
    let mut seen_systems = HashSet::new();
    let mut added = 0usize;
    for root in gamelist_roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            errors.push(format!("Reading {}: failed", root.display()));
            continue;
        };
        let mut system_dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        system_dirs.sort();
        for sys_dir in system_dirs {
            if added >= MAX_ESDE_GAMES {
                errors.push(format!(
                    "Only the first {MAX_ESDE_GAMES} ES-DE games were read"
                ));
                return;
            }
            let xml_path = sys_dir.join("gamelist.xml");
            let Ok(meta) = std::fs::symlink_metadata(&xml_path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_XML_BYTES {
                continue;
            }
            let system = sys_dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if system.is_empty() || !seen_systems.insert(system.to_ascii_lowercase()) {
                continue;
            }
            let mut buf = Vec::with_capacity(meta.len().min(MAX_XML_BYTES) as usize);
            if std::fs::File::open(&xml_path)
                .and_then(|f| f.take(MAX_XML_BYTES + 1).read_to_end(&mut buf))
                .is_err()
                || buf.len() as u64 > MAX_XML_BYTES
            {
                errors.push(format!("Reading {}: failed", xml_path.display()));
                continue;
            }
            // ES-DE stores gamelist.xml separately from ROMs; pick the matching ROM subfolder if present.
            let base_dir = rom_roots
                .iter()
                .map(|rom_root| rom_root.join(&system))
                .find(|candidate| candidate.is_dir())
                .unwrap_or_else(|| sys_dir.clone());
            match parse_gamelist(
                &buf,
                &system,
                &base_dir,
                media_root,
                MAX_ESDE_GAMES - added,
                &mut resolve_launch,
            ) {
                Ok((found, truncated)) => {
                    added += found.len();
                    games.extend(found);
                    if truncated {
                        errors.push(format!(
                            "Only the first {MAX_ESDE_GAMES} ES-DE games were read"
                        ));
                        return;
                    }
                }
                Err(error) => errors.push(format!("Reading {}: {error}", xml_path.display())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_XML: &str = include_str!("fixtures/esde/gamelist.xml");

    #[test]
    fn parses_recorded_gamelist_with_media_playtime_and_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("media");
        let cover1 = media.join("chrono-cover.png");
        let cover2 = media.join("pixel-thumb.jpg");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(&cover1, b"png").unwrap();
        std::fs::write(&cover2, b"jpg").unwrap();
        std::fs::write(dir.path().join("Chrono Sample (USA).sfc"), b"rom").unwrap();
        std::fs::write(dir.path().join("Pixel Runner.sfc"), b"rom").unwrap();
        std::fs::write(dir.path().join("Hidden Demo.sfc"), b"rom").unwrap();

        let (games, truncated) = parse_gamelist(
            SAMPLE_XML.as_bytes(),
            "snes",
            dir.path(),
            None,
            100,
            |_, _| {
                Some(Launch::Program {
                    program: "/usr/bin/retroarch".into(),
                    arguments: String::new(),
                })
            },
        )
        .unwrap();
        assert!(!truncated);
        assert_eq!(games.len(), 2);

        assert_eq!(games[0].source, Source::Emulator);
        assert!(games[0].id.starts_with("rom:"));
        assert!(games[0].install_dir.is_empty());
        assert_eq!(games[0].name, "Chrono Sample");
        assert_eq!(
            games[0].cover,
            Some(paths::clean_canonical(
                std::fs::canonicalize(&cover1).unwrap()
            ))
        );
        assert_eq!(games[0].playtime_minutes, Some(61));
        assert_eq!(games[0].last_played, Some(1_798_749_000));

        assert_eq!(games[1].name, "Pixel Runner");
        assert_eq!(
            games[1].cover,
            Some(paths::clean_canonical(
                std::fs::canonicalize(&cover2).unwrap()
            ))
        );
        assert_eq!(games[1].playtime_minutes, Some(2));
        assert_eq!(games[1].last_played, Some(1_794_734_100));
    }

    #[test]
    fn falls_back_to_esde_downloaded_media_covers_and_rejects_outside_paths() {
        let dir = tempfile::tempdir().unwrap();
        let rom_dir = dir.path().join("roms/snes");
        let media = dir.path().join("downloaded_media");
        let outside = dir.path().join("outside_secret.png");
        let cover = media.join("snes/covers/Pixel Runner.png");
        std::fs::create_dir_all(&rom_dir).unwrap();
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(rom_dir.join("Pixel Runner.sfc"), b"rom").unwrap();
        std::fs::write(&cover, b"png").unwrap();
        std::fs::write(&outside, b"secret").unwrap();

        let xml = format!(
            r#"<gameList><game><path>./Pixel Runner.sfc</path><name>Pixel Runner</name><image>{}</image></game></gameList>"#,
            outside.display()
        );
        let (games, _) = parse_gamelist(
            xml.as_bytes(),
            "snes",
            &rom_dir,
            Some(&media),
            10,
            |_, _| None,
        )
        .unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(
            games[0].cover,
            Some(paths::clean_canonical(
                std::fs::canonicalize(&cover).unwrap()
            ))
        );
        let no_media_xml = format!(
            r#"<gameList><game><path>./Pixel Runner.sfc</path><name>Pixel Runner</name><image>{}</image></game></gameList>"#,
            outside.display()
        );
        let (games, _) = parse_gamelist(
            no_media_xml.as_bytes(),
            "snes",
            &rom_dir,
            None,
            10,
            |_, _| None,
        )
        .unwrap();
        assert_eq!(games[0].cover, None);
    }
}
