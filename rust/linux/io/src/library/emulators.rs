//! Linux locator for RetroArch playlists, ES-DE/EmulationStation gamelists and standalone
//! emulators (native, Flatpak and AppImage locations), delegating all parsing to
//! `butterpollo_session::library::{retroarch, esde, emulators}`.
use butterpollo_session::library::{
    Game, Launch,
    emulators::{self, EMULATORS, EmulatorSpec},
    esde, retroarch,
};
use std::path::{Path, PathBuf};

fn xdg_dir(home: &Path, var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
}

fn find_appimage(search_dirs: &[PathBuf], prefixes: &[&str]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    const MAX_APPIMAGE_ENTRIES: usize = 2_000;
    if prefixes.is_empty() {
        return None;
    }
    for dir in search_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.take(MAX_APPIMAGE_ENTRIES).flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".appimage")
                || !prefixes
                    .iter()
                    .any(|prefix| lower.starts_with(&prefix.to_ascii_lowercase()))
            {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_file()
                && !meta.file_type().is_symlink()
                && meta.permissions().mode() & 0o111 != 0
            {
                return Some(path);
            }
        }
    }
    None
}

fn find_emulator_binary(spec: &EmulatorSpec, appimage_dirs: &[PathBuf]) -> Option<PathBuf> {
    spec.linux_bins
        .iter()
        .find_map(|name| crate::process::find_program(name))
        .or_else(|| find_appimage(appimage_dirs, spec.appimage_prefixes))
}

fn config_dirs_for(home: &Path, spec: &EmulatorSpec) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = spec
        .linux_config_dirs
        .iter()
        .map(|rel| home.join(rel))
        .collect();
    if !spec.flatpak_id.is_empty() {
        let base = home.join(".var/app").join(spec.flatpak_id);
        dirs.push(base.join("config").join(spec.id));
        dirs.push(base.join("data").join(spec.id));
        // Flatpak Dolphin/Cemu/PCSX2 keep their usual subfolder names under config/data.
        for rel in spec.linux_config_dirs {
            if let Some(leaf) = Path::new(rel).file_name() {
                dirs.push(base.join("config").join(leaf));
                dirs.push(base.join("data").join(leaf));
            }
        }
    }
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

fn esde_launch(
    system: &str,
    rom_path: &Path,
    appimage_dirs: &[PathBuf],
) -> Option<Launch> {
    let emu_id = match system.to_ascii_lowercase().as_str() {
        "gc" | "gamecube" | "wii" => "dolphin",
        "ps2" => "pcsx2",
        "psx" | "ps1" => "duckstation",
        "psp" => "ppsspp",
        "ps3" => "rpcs3",
        "wiiu" => "cemu",
        _ => return None,
    };
    let spec = EMULATORS.iter().find(|s| s.id == emu_id)?;
    let arg = format!("'{}'", rom_path.to_string_lossy().replace('\'', "'\\''"));
    if let Some(exe) = find_emulator_binary(spec, appimage_dirs) {
        let mut words: Vec<String> = spec.launch_prefix.iter().map(|s| (*s).to_owned()).collect();
        words.push(arg);
        return Some(Launch::Program {
            program: exe.to_string_lossy().into_owned(),
            arguments: words.join(" "),
        });
    }
    if let Some(flatpak) = super::flatpak(spec.flatpak_id) {
        let mut words = vec!["run".to_owned(), spec.flatpak_id.to_owned()];
        words.extend(spec.launch_prefix.iter().map(|s| (*s).to_owned()));
        words.push(arg);
        return Some(Launch::Program {
            program: flatpak.to_string_lossy().into_owned(),
            arguments: words.join(" "),
        });
    }
    None
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let config = xdg_dir(&home, "XDG_CONFIG_HOME", ".config");
    let appimage_dirs = vec![
        home.join("Applications"),
        home.join(".local/bin"),
        home.join("Emulation/tools/launchers"),
    ];

    // RetroArch playlists (native + Flatpak).
    let retro_native = config.join("retroarch");
    let retro_flatpak = home.join(".var/app/org.libretro.RetroArch/config/retroarch");
    let retro_exe = crate::process::find_program("retroarch")
        .or_else(|| find_appimage(&appimage_dirs, &["RetroArch", "retroarch"]));
    let retro_flatpak_bin = super::flatpak("org.libretro.RetroArch");
    let core_dirs: Vec<PathBuf> = [
        retro_native.join("cores"),
        retro_flatpak.join("cores"),
        PathBuf::from("/usr/lib/libretro"),
        PathBuf::from("/usr/lib64/libretro"),
        PathBuf::from("/usr/lib/x86_64-linux-gnu/libretro"),
        PathBuf::from("/usr/lib/aarch64-linux-gnu/libretro"),
    ]
    .into_iter()
    .filter(|d| d.is_dir())
    .collect();
    let playlist_dirs = vec![
        retro_native.join("playlists"),
        retro_flatpak.join("playlists"),
    ];
    let thumbs = [retro_native.join("thumbnails"), retro_flatpak.join("thumbnails")]
        .into_iter()
        .find(|d| d.is_dir());
    retroarch::scan_playlists(
        &playlist_dirs,
        retro_exe.as_deref(),
        retro_flatpak_bin.as_deref(),
        &core_dirs,
        thumbs.as_deref(),
        games,
        errors,
    );

    // ES-DE and EmulationStation gamelists (EmuDeck layout included).
    let gamelist_roots = vec![
        home.join("ES-DE/gamelists"),
        home.join(".emulationstation/gamelists"),
        config.join("ES-DE/gamelists"),
    ];
    let rom_roots = vec![
        home.join("Emulation/roms"),
        home.join("ROMs"),
        home.join("Games/ROMs"),
    ];
    let media_root = [
        home.join("Emulation/tools/downloaded_media"),
        home.join("ES-DE/downloaded_media"),
    ]
    .into_iter()
    .find(|d| d.is_dir());
    esde::scan_gamelists(
        &gamelist_roots,
        &rom_roots,
        media_root.as_deref(),
        games,
        errors,
        |system, rom| esde_launch(system, rom, &appimage_dirs),
    );

    // Standalone emulators via shared table-driven reader.
    for spec in EMULATORS {
        let exe = find_emulator_binary(spec, &appimage_dirs);
        let flatpak = super::flatpak(spec.flatpak_id);
        for cfg_dir in config_dirs_for(&home, spec) {
            emulators::scan_emulator(
                spec,
                &cfg_dir,
                exe.as_deref(),
                flatpak.as_deref(),
                games,
                errors,
            );
        }
    }
}
