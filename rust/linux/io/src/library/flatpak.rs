//! Installed Flatpak game entries discovered from user and system export directories.
//!
//! Keeps the existing `menu:<desktop_id>` identifier so previously imported Flatpak games keep
//! their settings and overrides. Adds hicolor icon resolution, `X-Flatpak` app-ID extraction and
//! `.flatpak-info` parsing for process tracking.
use super::stores::plain;
use super::{bytes, catalogue, menu};
use butterpollo_session::library::Game;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

const ICON_SIZES: &[&str] = &["512x512", "256x256", "128x128", "64x64", "scalable"];

/// `flatpak run` options that consume the next word when written without `=`.
const VALUE_FLAGS: &[&str] = &[
    "--arch",
    "--branch",
    "--command",
    "--commit",
    "--cwd",
    "--device",
    "--env",
    "--env-fd",
    "--filesystem",
    "--installation",
    "--nofilesystem",
    "--nosocket",
    "--own-name",
    "--runtime",
    "--runtime-version",
    "--share",
    "--socket",
    "--system-own-name",
    "--system-talk-name",
    "--talk-name",
    "--unshare",
    "--app-path",
    "--usr-path",
];

/// Extract a Flatpak application ID from a `.desktop` entry's `X-Flatpak` field or `Exec` words.
pub(super) fn entry_app_id(
    entry: &std::collections::BTreeMap<&str, &str>,
    exec_words: &[String],
) -> Option<String> {
    if let Some(id) = entry
        .get("X-Flatpak")
        .map(|s| s.trim())
        .filter(|s| plain(s))
    {
        return Some(id.to_owned());
    }
    let mut iter = exec_words.iter().skip(1);
    if iter.next().map(String::as_str) != Some("run") {
        return None;
    }
    while let Some(word) = iter.next() {
        if word == "--" {
            return iter.next().filter(|id| plain(id)).cloned();
        }
        if word.starts_with('-') {
            if !word.contains('=') && VALUE_FLAGS.contains(&word.as_str()) {
                let _ = iter.next();
            }
            continue;
        }
        if plain(word) {
            return Some(word.clone());
        }
    }
    None
}

/// Resolve an exported Flatpak icon name under `<export_root>/icons/hicolor/*/apps/`.
fn resolve_icon(export_root: &Path, icon: &str) -> Option<PathBuf> {
    if icon.is_empty() {
        return None;
    }
    let as_path = PathBuf::from(icon);
    if as_path.is_absolute() {
        return butterpollo_session::library::paths::checked_file_within(&as_path, &[export_root]);
    }
    if !plain(icon) {
        return None;
    }
    for size in ICON_SIZES {
        for ext in ["png", "svg"] {
            let candidate = export_root
                .join("icons/hicolor")
                .join(size)
                .join("apps")
                .join(format!("{icon}.{ext}"));
            if let Some(verified) =
                butterpollo_session::library::paths::checked_file_within(&candidate, &[export_root])
            {
                return Some(verified);
            }
        }
    }
    None
}

/// Parse the running application ID from a Flatpak sandbox's `/.flatpak-info` file.
pub(super) fn parse_flatpak_info(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut in_app = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_app = line == "[Application]";
        } else if in_app
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "name"
        {
            let id = value.trim();
            return plain(id).then(|| id.to_owned());
        }
    }
    None
}

/// Parse one exported Flatpak `.desktop` file, resolving its hicolor icon when not absolute.
fn parse_entry(path: &Path, export_root: &Path, text: &str) -> Option<Game> {
    let fields = menu::parse_desktop_fields(text);
    let mut game = menu::menu_entry_with_fields(path, &fields)?;
    if game.cover.is_none() {
        let icon = fields.get("Icon").copied().unwrap_or("");
        game.cover = resolve_icon(export_root, icon);
    }
    Some(game)
}

/// Return the default user and system Flatpak export roots (`.../exports/share`).
pub(super) fn export_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let home = std::env::home_dir();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))
    {
        roots.push(data.join("flatpak/exports/share"));
    }
    roots.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    roots
}

fn discover_in(
    roots: &[PathBuf],
    catalogued: &HashSet<String>,
    games: &mut Vec<Game>,
    errors: &mut Vec<String>,
) {
    let mut seen: BTreeSet<String> = games
        .iter()
        .filter(|game| game.source == butterpollo_session::library::Source::Local)
        .filter_map(|game| game.id.strip_prefix("menu:"))
        .map(|id| format!("{id}.desktop"))
        .collect();
    let mut scanned = BTreeSet::new();
    for root in roots.iter().filter(|root| root.is_absolute()) {
        if !scanned.insert(root.clone()) {
            continue;
        }
        for path in catalogue(&root.join("applications"), errors) {
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !id.ends_with(".desktop") || !seen.insert(id.to_owned()) {
                continue;
            }
            let text = bytes(&path, 256 * 1024).map_err(|error| {
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_none_or(|error| error.kind() != std::io::ErrorKind::NotFound)
                {
                    errors.push(format!("Reading {}: {error:#}", path.display()));
                }
            });
            if let Some(game) = text
                .ok()
                .and_then(|text| parse_entry(&path, root, &String::from_utf8_lossy(&text)))
                && !catalogued.contains(&game.name.to_lowercase())
            {
                games.push(game);
            }
        }
    }
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let catalogued = menu::catalogued_names(games);
    discover_in(&export_roots(), &catalogued, games, errors);
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME_DESKTOP: &str = include_str!("fixtures/flatpak/org.example.RetroGame.desktop");
    const BOTTLES_DESKTOP: &str = include_str!("fixtures/flatpak/com.usebottles.bottles.desktop");
    const FLATPAK_INFO: &[u8] = include_bytes!("fixtures/flatpak/flatpak-info.sample");

    #[test]
    fn parses_flatpak_game_resolves_hicolor_icon_and_skips_store_clients() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("exports/share");
        let apps = export.join("applications");
        let icon = export.join("icons/hicolor/256x256/apps/org.example.RetroGame.png");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(&icon, b"png").unwrap();

        // Point Exec at `/bin/true`? No, check flatpak exists or skip exec assertion when absent.
        let desktop_text = if crate::process::find_program("flatpak").is_some() {
            GAME_DESKTOP.to_owned()
        } else {
            GAME_DESKTOP.replace("/usr/bin/flatpak", "/bin/true")
        };
        std::fs::write(apps.join("org.example.RetroGame.desktop"), &desktop_text).unwrap();
        std::fs::write(apps.join("com.usebottles.bottles.desktop"), BOTTLES_DESKTOP).unwrap();

        let (mut games, mut errors) = (vec![], vec![]);
        discover_in(&[export], &HashSet::new(), &mut games, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "menu:org.example.RetroGame");
        assert_eq!(games[0].name, "Retro Sample Game");
        assert_eq!(games[0].cover.as_deref(), Some(icon.as_path()));
    }

    #[test]
    fn extracts_app_id_and_parses_flatpak_info() {
        let fields = menu::parse_desktop_fields(GAME_DESKTOP);
        assert_eq!(
            entry_app_id(&fields, &[]).as_deref(),
            Some("org.example.RetroGame")
        );
        let fallback_words = vec![
            "/usr/bin/flatpak".into(),
            "run".into(),
            "--branch=stable".into(),
            "org.example.Fallback".into(),
        ];
        let empty = std::collections::BTreeMap::new();
        assert_eq!(
            entry_app_id(&empty, &fallback_words).as_deref(),
            Some("org.example.Fallback")
        );
        let spaced_flags = vec![
            "/usr/bin/flatpak".into(),
            "run".into(),
            "--command".into(),
            "custom-bin".into(),
            "--branch".into(),
            "stable".into(),
            "org.example.Spaced".into(),
        ];
        assert_eq!(
            entry_app_id(&empty, &spaced_flags).as_deref(),
            Some("org.example.Spaced")
        );
        let file_forwarding = vec![
            "flatpak".into(),
            "run".into(),
            "--branch=stable".into(),
            "--arch=x86_64".into(),
            "--command=retro-game".into(),
            "--file-forwarding".into(),
            "org.x.Y".into(),
            "@@u".into(),
            "%U".into(),
            "@@".into(),
        ];
        assert_eq!(
            entry_app_id(&empty, &file_forwarding).as_deref(),
            Some("org.x.Y")
        );
        assert_eq!(
            parse_flatpak_info(FLATPAK_INFO).as_deref(),
            Some("org.example.RetroGame")
        );
        assert_eq!(parse_flatpak_info(b"[Instance]\nname=nope\n"), None);
    }

    #[test]
    fn rejects_icon_path_traversal() {
        let dir = tempfile::tempdir().unwrap();
        assert!(resolve_icon(dir.path(), "../secret").is_none());
        assert!(resolve_icon(dir.path(), "a/b").is_none());
    }
}
