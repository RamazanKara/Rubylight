//! Table-driven read-only game-list reader for major standalone emulators on Linux and Windows.
//!
//! Covers Dolphin, PCSX2, DuckStation, PPSSPP, RPCS3, Cemu and xemu from native, Flatpak,
//! AppImage and Windows locations using their documented command-line flags and local covers.
use super::{Game, Launch, Source, folder_key, retroarch::quote_arg, rom::clean_rom_title};
use serde::Deserialize;
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum entries inspected across a single emulator scan.
pub const MAX_EMULATOR_ENTRIES: usize = 20_000;
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 6;
const COVER_EXTS: [&str; 3] = ["png", "jpg", "jpeg"];

/// How an emulator stores its configured game folders or game list on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigFormat {
    /// `[General]` `ISOPath0..N` + `RecursiveISOPaths` (Dolphin).
    DolphinIni,
    /// `[GameList]` `Paths` + `RecursivePaths` (PCSX2, DuckStation).
    GameListIni,
    /// `[Recent]` `FileName0..N` (PPSSPP).
    RecentFilesIni,
    /// `games.yml` mapping `SERIAL: /path/to/game` (RPCS3).
    Rpcs3Yaml,
    /// `settings.xml` `<GamePaths><Entry>` (Cemu).
    CemuXml,
    /// `xemu.toml` `[sys.files] dvd_path` (xemu).
    XemuToml,
}

/// One row of the table-driven standalone emulator registry.
#[derive(Clone, Copy, Debug)]
pub struct EmulatorSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub format: ConfigFormat,
    pub config_rel: &'static str,
    pub extensions: &'static [&'static str],
    pub cover_dirs: &'static [&'static str],
    pub launch_prefix: &'static [&'static str],
    pub flatpak_id: &'static str,
    pub linux_config_dirs: &'static [&'static str],
    pub linux_bins: &'static [&'static str],
    pub appimage_prefixes: &'static [&'static str],
    pub windows_config_dirs: &'static [&'static str],
    pub windows_exes: &'static [&'static str],
}

/// Table of supported standalone emulators and their documented CLI launch flags.
pub const EMULATORS: &[EmulatorSpec] = &[
    EmulatorSpec {
        id: "dolphin",
        name: "Dolphin",
        format: ConfigFormat::DolphinIni,
        config_rel: "Config/Dolphin.ini",
        extensions: &[".iso", ".gcm", ".rvz", ".wbfs", ".wad", ".ciso", ".gcz", ".dol"],
        cover_dirs: &["Cache/GameCovers"],
        launch_prefix: &["-b", "-e"],
        flatpak_id: "org.DolphinEmu.dolphin-emu",
        linux_config_dirs: &[".local/share/dolphin-emu"],
        linux_bins: &["dolphin-emu", "dolphin-emu-nogui"],
        appimage_prefixes: &["Dolphin", "dolphin-emu"],
        windows_config_dirs: &["Dolphin Emulator"],
        windows_exes: &["Dolphin.exe"],
    },
    EmulatorSpec {
        id: "pcsx2",
        name: "PCSX2",
        format: ConfigFormat::GameListIni,
        config_rel: "inis/PCSX2.ini",
        extensions: &[".iso", ".chd", ".cso", ".zso", ".gz", ".bin", ".elf"],
        cover_dirs: &["covers"],
        launch_prefix: &["-batch", "-fullscreen", "--"],
        flatpak_id: "net.pcsx2.PCSX2",
        linux_config_dirs: &[".config/PCSX2"],
        linux_bins: &["pcsx2-qt", "pcsx2"],
        appimage_prefixes: &["PCSX2", "pcsx2"],
        windows_config_dirs: &["PCSX2"],
        windows_exes: &["pcsx2-qt.exe", "pcsx2.exe"],
    },
    EmulatorSpec {
        id: "duckstation",
        name: "DuckStation",
        format: ConfigFormat::GameListIni,
        config_rel: "settings.ini",
        extensions: &[".chd", ".cue", ".iso", ".pbp", ".m3u", ".bin"],
        cover_dirs: &["covers"],
        launch_prefix: &["-batch", "-fullscreen", "--"],
        flatpak_id: "org.duckstation.DuckStation",
        linux_config_dirs: &[".local/share/duckstation", ".config/duckstation"],
        linux_bins: &["duckstation-qt", "duckstation"],
        appimage_prefixes: &["DuckStation", "duckstation"],
        windows_config_dirs: &["DuckStation"],
        windows_exes: &["duckstation-qt-x64-ReleaseLTCG.exe", "duckstation-qt.exe"],
    },
    EmulatorSpec {
        id: "ppsspp",
        name: "PPSSPP",
        format: ConfigFormat::RecentFilesIni,
        config_rel: "PSP/SYSTEM/ppsspp.ini",
        extensions: &[".iso", ".cso", ".chd", ".pbp"],
        cover_dirs: &[],
        launch_prefix: &["--fullscreen"],
        flatpak_id: "org.ppsspp.PPSSPP",
        linux_config_dirs: &[".config/ppsspp"],
        linux_bins: &["PPSSPPQt", "PPSSPPSDL", "ppsspp"],
        appimage_prefixes: &["PPSSPP", "ppsspp"],
        windows_config_dirs: &["PPSSPP"],
        windows_exes: &["PPSSPPWindows64.exe", "PPSSPPWindows.exe"],
    },
    EmulatorSpec {
        id: "rpcs3",
        name: "RPCS3",
        format: ConfigFormat::Rpcs3Yaml,
        config_rel: "games.yml",
        extensions: &[],
        cover_dirs: &[],
        launch_prefix: &["--no-gui"],
        flatpak_id: "net.rpcs3.RPCS3",
        linux_config_dirs: &[".config/rpcs3"],
        linux_bins: &["rpcs3"],
        appimage_prefixes: &["rpcs3", "RPCS3"],
        windows_config_dirs: &["rpcs3"],
        windows_exes: &["rpcs3.exe"],
    },
    EmulatorSpec {
        id: "cemu",
        name: "Cemu",
        format: ConfigFormat::CemuXml,
        config_rel: "settings.xml",
        extensions: &[".wua", ".wud", ".wux", ".rpx"],
        cover_dirs: &[],
        launch_prefix: &["-f", "-g"],
        flatpak_id: "info.cemu.Cemu",
        linux_config_dirs: &[".local/share/cemu", ".config/cemu"],
        linux_bins: &["cemu", "Cemu"],
        appimage_prefixes: &["Cemu", "cemu"],
        windows_config_dirs: &["Cemu"],
        windows_exes: &["Cemu.exe"],
    },
    EmulatorSpec {
        id: "xemu",
        name: "xemu",
        format: ConfigFormat::XemuToml,
        config_rel: "xemu.toml",
        extensions: &[".iso", ".xiso"],
        cover_dirs: &[],
        launch_prefix: &["-full-screen", "-dvd_path"],
        flatpak_id: "app.xemu.xemu",
        linux_config_dirs: &[".local/share/xemu/xemu"],
        linux_bins: &["xemu"],
        appimage_prefixes: &["xemu"],
        windows_config_dirs: &["xemu/xemu"],
        windows_exes: &["xemu.exe"],
    },
];

/// A discovered game folder with recursion flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameFolder {
    pub path: PathBuf,
    pub recursive: bool,
}

/// Extracted configuration entries from an emulator's config file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedConfig {
    pub folders: Vec<GameFolder>,
    pub files: Vec<(Option<String>, PathBuf)>,
}

/// Parse an emulator configuration file according to `format`.
pub fn parse_config(format: ConfigFormat, text: &str) -> ParsedConfig {
    match format {
        ConfigFormat::DolphinIni => parse_dolphin_ini(text),
        ConfigFormat::GameListIni => parse_gamelist_ini(text),
        ConfigFormat::RecentFilesIni => parse_recent_ini(text),
        ConfigFormat::Rpcs3Yaml => parse_rpcs3_yaml(text),
        ConfigFormat::CemuXml => parse_cemu_xml(text),
        ConfigFormat::XemuToml => parse_xemu_toml(text),
    }
}

fn parse_dolphin_ini(text: &str) -> ParsedConfig {
    let mut section = "";
    let mut recursive = false;
    let mut indexed = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if !section.eq_ignore_ascii_case("General") {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.eq_ignore_ascii_case("RecursiveISOPaths") {
            recursive = value.eq_ignore_ascii_case("true") || value == "1";
        } else if key
            .strip_prefix("ISOPath")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
            && !value.is_empty()
        {
            indexed.push(PathBuf::from(value));
        }
    }
    ParsedConfig {
        folders: indexed
            .into_iter()
            .filter(|p| p.is_absolute())
            .map(|path| GameFolder { path, recursive })
            .collect(),
        files: vec![],
    }
}

fn parse_gamelist_ini(text: &str) -> ParsedConfig {
    let mut section = "";
    let mut folders = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if !section.eq_ignore_ascii_case("GameList") {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let recursive = if key.eq_ignore_ascii_case("RecursivePaths") {
            true
        } else if key.eq_ignore_ascii_case("Paths") {
            false
        } else {
            continue;
        };
        for part in value.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let path = PathBuf::from(part);
            if path.is_absolute() {
                folders.push(GameFolder { path, recursive });
            }
        }
    }
    ParsedConfig {
        folders,
        files: vec![],
    }
}

fn parse_recent_ini(text: &str) -> ParsedConfig {
    let mut section = "";
    let mut files = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if !section.eq_ignore_ascii_case("Recent") {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key
            .strip_prefix("FileName")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                files.push((None, path));
            }
        }
    }
    ParsedConfig {
        folders: vec![],
        files,
    }
}

fn parse_rpcs3_yaml(text: &str) -> ParsedConfig {
    let mut files = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line == "---" {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let id = key.trim().trim_matches(['"', '\'']);
        let path_str = value.trim().trim_matches(['"', '\'']);
        if id.is_empty()
            || path_str.is_empty()
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            continue;
        }
        let path = PathBuf::from(path_str);
        if path.is_absolute() {
            files.push((Some(id.to_owned()), path));
        }
    }
    ParsedConfig {
        folders: vec![],
        files,
    }
}

#[derive(Deserialize)]
struct CemuSettings {
    #[serde(rename = "GamePaths", default)]
    game_paths: Option<CemuGamePaths>,
}

#[derive(Deserialize)]
struct CemuGamePaths {
    #[serde(rename = "Entry", default)]
    entries: Vec<String>,
}

fn parse_cemu_xml(text: &str) -> ParsedConfig {
    let settings: CemuSettings =
        quick_xml::de::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(CemuSettings {
            game_paths: None,
        });
    let folders = settings
        .game_paths
        .into_iter()
        .flat_map(|gp| gp.entries)
        .filter_map(|entry| {
            let trimmed = entry.trim();
            let path = PathBuf::from(trimmed);
            (!trimmed.is_empty() && path.is_absolute()).then_some(GameFolder {
                path,
                recursive: true,
            })
        })
        .collect();
    ParsedConfig {
        folders,
        files: vec![],
    }
}

fn parse_xemu_toml(text: &str) -> ParsedConfig {
    let mut section = "";
    let mut files = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if !section.eq_ignore_ascii_case("sys.files") {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("dvd_path")
        {
            let value = value.trim().trim_matches(['"', '\'']);
            let path = PathBuf::from(value);
            if !value.is_empty() && path.is_absolute() {
                files.push((None, path));
            }
        }
    }
    ParsedConfig {
        folders: vec![],
        files,
    }
}

/// Extract `TITLE` from a PS3 `PARAM.SFO` binary header (bounds-checked, no `unsafe`).
pub fn parse_param_sfo_title(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 20 || &bytes[0..4] != b"\0PSF" {
        return None;
    }
    let key_table = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let data_table = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    let count = u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize;
    if count > 4096 || key_table > bytes.len() || data_table > bytes.len() {
        return None;
    }
    for i in 0..count {
        let base = 20usize.checked_add(i.checked_mul(16)?)?;
        let entry = bytes.get(base..base + 16)?;
        let key_off = u16::from_le_bytes(entry[0..2].try_into().ok()?) as usize;
        let data_len = u32::from_le_bytes(entry[4..8].try_into().ok()?) as usize;
        let data_off = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let key_start = key_table.checked_add(key_off)?;
        let key_slice = bytes.get(key_start..)?;
        let key_end = key_slice.iter().position(|&b| b == 0)?;
        if &key_slice[..key_end] == b"TITLE" {
            let start = data_table.checked_add(data_off)?;
            let raw = bytes.get(start..start.checked_add(data_len)?)?;
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            let title = std::str::from_utf8(&raw[..end]).ok()?.trim();
            return (!title.is_empty() && !title.chars().any(char::is_control))
                .then(|| title.to_owned());
        }
    }
    None
}

#[derive(Deserialize)]
struct CemuMeta {
    #[serde(default)]
    longname_en: Option<String>,
    #[serde(default)]
    shortname_en: Option<String>,
}

/// Extract `<longname_en>` (or `<shortname_en>`) from a Cemu `meta.xml` file.
pub fn parse_cemu_meta_title(text: &str) -> Option<String> {
    let meta: CemuMeta = quick_xml::de::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    [meta.longname_en, meta.shortname_en]
        .into_iter()
        .flatten()
        .map(|s| s.replace(['\r', '\n'], " ").trim().to_owned())
        .find(|s| !s.is_empty())
}

fn find_local_cover(config_dir: &Path, spec: &EmulatorSpec, game_path: &Path, key: Option<&str>) -> Option<PathBuf> {
    if let Some(parent) = game_path.parent() {
        let stem = game_path.file_stem().map(|s| s.to_string_lossy());
        if let Some(stem) = stem
            && let Some(found) = COVER_EXTS
                .iter()
                .map(|ext| parent.join(format!("{stem}.{ext}")))
                .find(|p| p.is_file())
        {
            return Some(found);
        }
    }
    if spec.id == "rpcs3" {
        let icon = game_path.join("ICON0.PNG");
        if icon.is_file() {
            return Some(icon);
        }
        let nested = game_path.join("PS3_GAME/ICON0.PNG");
        if nested.is_file() {
            return Some(nested);
        }
    }
    let stem = game_path.file_stem().map(|s| s.to_string_lossy().into_owned());
    for dir_rel in spec.cover_dirs {
        let dir = config_dir.join(dir_rel);
        for candidate_stem in [key, stem.as_deref()].into_iter().flatten() {
            if candidate_stem.is_empty() || candidate_stem.contains(['/', '\\', '\0']) {
                continue;
            }
            if let Some(found) = COVER_EXTS
                .iter()
                .map(|ext| dir.join(format!("{candidate_stem}.{ext}")))
                .find(|p| p.is_file())
            {
                return Some(found);
            }
        }
    }
    None
}

fn build_launch(spec: &EmulatorSpec, exe: Option<&Path>, flatpak_bin: Option<&Path>, target: &Path) -> Option<Launch> {
    let target_arg = quote_arg(&target.to_string_lossy());
    if let Some(exe) = exe {
        let mut words: Vec<String> = spec.launch_prefix.iter().map(|s| (*s).to_owned()).collect();
        words.push(target_arg);
        return Some(Launch::Program {
            program: exe.to_string_lossy().into_owned(),
            arguments: words.join(" "),
        });
    }
    if let Some(flatpak) = flatpak_bin
        && !spec.flatpak_id.is_empty()
    {
        let mut words = vec!["run".to_owned(), spec.flatpak_id.to_owned()];
        words.extend(spec.launch_prefix.iter().map(|s| (*s).to_owned()));
        words.push(target_arg);
        return Some(Launch::Program {
            program: flatpak.to_string_lossy().into_owned(),
            arguments: words.join(" "),
        });
    }
    None
}

fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() as u64 <= limit).then_some(buf)
}

fn matches_ext(path: &Path, extensions: &[&str]) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    extensions
        .iter()
        .any(|ext| lower.len() > ext.len() && lower.ends_with(ext))
}

fn resolve_game_title(spec: &EmulatorSpec, target: &Path, key: Option<&str>) -> String {
    if spec.id == "rpcs3" {
        for sfo in [target.join("PARAM.SFO"), target.join("PS3_GAME/PARAM.SFO")] {
            if let Some(bytes) = read_bounded(&sfo, 256 * 1024)
                && let Some(title) = parse_param_sfo_title(&bytes)
            {
                return title;
            }
        }
    }
    if spec.id == "cemu"
        && let Some(parent) = target.parent()
    {
        for meta in [
            parent.join("meta.xml"),
            parent.join("../meta/meta.xml"),
            parent.join("../meta.xml"),
        ] {
            if let Some(bytes) = read_bounded(&meta, 256 * 1024)
                && let Ok(text) = std::str::from_utf8(&bytes)
                && let Some(title) = parse_cemu_meta_title(text)
            {
                return title;
            }
        }
    }
    let raw = target
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cleaned = clean_rom_title(&raw);
    if !cleaned.is_empty() {
        cleaned
    } else {
        key.unwrap_or(spec.name).to_owned()
    }
}

/// Scan one emulator's config directory using `spec`, keeping work bounded to `MAX_EMULATOR_ENTRIES`.
pub fn scan_emulator(
    spec: &EmulatorSpec,
    config_dir: &Path,
    exe: Option<&Path>,
    flatpak_bin: Option<&Path>,
    games: &mut Vec<Game>,
    errors: &mut Vec<String>,
) {
    let config_path = config_dir.join(spec.config_rel);
    let Some(bytes) = read_bounded(&config_path, MAX_CONFIG_BYTES) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let parsed = parse_config(spec.format, &text);
    let mut seen_targets = HashSet::new();
    let mut entries_seen = 0usize;

    for (key, path) in parsed.files {
        if entries_seen >= MAX_EMULATOR_ENTRIES {
            errors.push(format!(
                "{}: Only the first {MAX_EMULATOR_ENTRIES} entries were read",
                spec.name
            ));
            return;
        }
        entries_seen += 1;
        if !path.exists() {
            continue;
        }
        let target_key = folder_key(&path.to_string_lossy());
        if !seen_targets.insert(target_key.clone()) {
            continue;
        }
        let title = resolve_game_title(spec, &path, key.as_deref());
        let mut game = Game::new(
            Source::Local,
            format!("emu:{}:{target_key}", spec.id),
            title,
            if path.is_dir() {
                &path
            } else {
                path.parent().unwrap_or(&path)
            },
            build_launch(spec, exe, flatpak_bin, &path),
        );
        game.cover = find_local_cover(config_dir, spec, &path, key.as_deref());
        games.push(game);
    }

    for folder in parsed.folders {
        if !folder.path.is_dir() {
            continue;
        }
        let mut queue = VecDeque::from([(folder.path, 0usize)]);
        while let Some((dir, depth)) = queue.pop_front() {
            let Ok(read_dir) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in read_dir {
                if entries_seen >= MAX_EMULATOR_ENTRIES {
                    errors.push(format!(
                        "{}: Only the first {MAX_EMULATOR_ENTRIES} entries were read",
                        spec.name
                    ));
                    return;
                }
                entries_seen += 1;
                let Ok(entry) = entry else { continue };
                let path = entry.path();
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    let hidden = path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(['.', '$']));
                    if folder.recursive && depth < MAX_SCAN_DEPTH && !hidden {
                        queue.push_back((path, depth + 1));
                    }
                    continue;
                }
                if !ft.is_file() || !matches_ext(&path, spec.extensions) {
                    continue;
                }
                let target_key = folder_key(&path.to_string_lossy());
                if !seen_targets.insert(target_key.clone()) {
                    continue;
                }
                let title = resolve_game_title(spec, &path, None);
                let mut game = Game::new(
                    Source::Local,
                    format!("emu:{}:{target_key}", spec.id),
                    title,
                    path.parent().unwrap_or(&path),
                    build_launch(spec, exe, flatpak_bin, &path),
                );
                game.cover = find_local_cover(config_dir, spec, &path, None);
                games.push(game);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn build_sfo(title: &str) -> Vec<u8> {
        let key = b"TITLE\0";
        let mut val = title.as_bytes().to_vec();
        val.push(0);
        let key_table = 20 + 16;
        let data_table = key_table + key.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"\0PSF");
        out.extend_from_slice(&[0x01, 0x01, 0x00, 0x00]);
        out.extend_from_slice(&(key_table as u32).to_le_bytes());
        out.extend_from_slice(&(data_table as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x0204u16.to_le_bytes());
        out.extend_from_slice(&(val.len() as u32).to_le_bytes());
        out.extend_from_slice(&(val.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(key);
        out.extend_from_slice(&val);
        out
    }

    fn spec(id: &str) -> &'static EmulatorSpec {
        EMULATORS.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn parses_all_emulator_config_formats_from_fixtures() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy();
        let fill = |s: &str| s.replace("__ROM_DIR__", &root);

        let dolphin = parse_config(
            ConfigFormat::DolphinIni,
            &fill(include_str!("fixtures/emulators/dolphin.ini")),
        );
        assert_eq!(dolphin.folders.len(), 2);
        assert!(dolphin.folders[0].recursive);

        let pcsx2 = parse_config(
            ConfigFormat::GameListIni,
            &fill(include_str!("fixtures/emulators/pcsx2.ini")),
        );
        assert_eq!(pcsx2.folders.len(), 2);
        assert!(!pcsx2.folders[0].recursive);
        assert!(pcsx2.folders[1].recursive);

        let duck = parse_config(
            ConfigFormat::GameListIni,
            &fill(include_str!("fixtures/emulators/duckstation.ini")),
        );
        assert_eq!(duck.folders.len(), 1);

        let psp = parse_config(
            ConfigFormat::RecentFilesIni,
            &fill(include_str!("fixtures/emulators/ppsspp.ini")),
        );
        assert_eq!(psp.files.len(), 2);

        let rpcs3 = parse_config(
            ConfigFormat::Rpcs3Yaml,
            &fill(include_str!("fixtures/emulators/rpcs3_games.yml")),
        );
        assert_eq!(rpcs3.files.len(), 2);
        assert_eq!(rpcs3.files[0].0.as_deref(), Some("BLUS30001"));

        let cemu = parse_config(
            ConfigFormat::CemuXml,
            &fill(include_str!("fixtures/emulators/cemu_settings.xml")),
        );
        assert_eq!(cemu.folders.len(), 1);

        let xemu = parse_config(
            ConfigFormat::XemuToml,
            &fill(include_str!("fixtures/emulators/xemu.toml")),
        );
        assert_eq!(xemu.files.len(), 1);
    }

    #[test]
    fn scans_rpcs3_sfo_and_cemu_meta_with_local_covers() {
        let dir = tempfile::tempdir().unwrap();
        let rpcs3_dir = dir.path().join("rpcs3");
        let ps3_game = dir.path().join("ps3/BLUS30001");
        std::fs::create_dir_all(&rpcs3_dir).unwrap();
        std::fs::create_dir_all(&ps3_game).unwrap();
        std::fs::write(ps3_game.join("PARAM.SFO"), build_sfo("Orbit Legends")).unwrap();
        std::fs::write(ps3_game.join("ICON0.PNG"), b"png").unwrap();
        let yml = include_str!("fixtures/emulators/rpcs3_games.yml")
            .replace("__ROM_DIR__", &dir.path().to_string_lossy());
        std::fs::write(rpcs3_dir.join("games.yml"), yml).unwrap();

        let (mut games, mut errors) = (vec![], vec![]);
        scan_emulator(
            spec("rpcs3"),
            &rpcs3_dir,
            Some(Path::new("/usr/bin/rpcs3")),
            None,
            &mut games,
            &mut errors,
        );
        assert!(errors.is_empty());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Orbit Legends");
        assert_eq!(games[0].cover, Some(ps3_game.join("ICON0.PNG")));
        assert!(games[0].launch.as_ref().unwrap().command().contains("--no-gui"));

        let cemu_dir = dir.path().join("cemu");
        let wiiu_code = dir.path().join("wiiu/game/code");
        std::fs::create_dir_all(&cemu_dir).unwrap();
        std::fs::create_dir_all(&wiiu_code).unwrap();
        std::fs::write(wiiu_code.join("game.rpx"), b"rpx").unwrap();
        std::fs::write(
            dir.path().join("wiiu/game/meta.xml"),
            include_str!("fixtures/emulators/cemu_meta.xml"),
        )
        .unwrap();
        let xml = include_str!("fixtures/emulators/cemu_settings.xml")
            .replace("__ROM_DIR__", &dir.path().to_string_lossy());
        std::fs::write(cemu_dir.join("settings.xml"), xml).unwrap();

        let (mut games, mut errors) = (vec![], vec![]);
        scan_emulator(
            spec("cemu"),
            &cemu_dir,
            Some(Path::new("/usr/bin/cemu")),
            None,
            &mut games,
            &mut errors,
        );
        assert!(errors.is_empty());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Sky Island Adventure");
        assert!(games[0].launch.as_ref().unwrap().command().contains("-f -g"));
    }

    #[test]
    fn scans_twenty_thousand_entries_under_two_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("dolphin");
        let roms = dir.path().join("roms");
        std::fs::create_dir_all(cfg.join("Config")).unwrap();
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::write(
            cfg.join("Config/Dolphin.ini"),
            format!("[General]\nISOPath0 = {}\nRecursiveISOPaths = false\n", roms.display()),
        )
        .unwrap();
        for i in 0..20_000 {
            let ext = if i % 10 == 0 { "iso" } else { "txt" };
            std::fs::File::create(roms.join(format!("entry_{i:05}.{ext}"))).unwrap();
        }
        let (mut games, mut errors) = (vec![], vec![]);
        let start = Instant::now();
        scan_emulator(
            spec("dolphin"),
            &cfg,
            Some(Path::new("/usr/bin/dolphin-emu")),
            None,
            &mut games,
            &mut errors,
        );
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_secs_f64() < 2.0,
            "20k scan took {:.3}s",
            elapsed.as_secs_f64()
        );
        assert_eq!(games.len(), 2_000);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
