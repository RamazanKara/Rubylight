//! Windows locator for RetroArch playlists, ES-DE/EmulationStation gamelists and standalone
//! emulators, delegating all parsing to `butterpollo_session::library::{retroarch, esde, emulators}`.
use butterpollo_session::library::{
    Game, Launch,
    emulators::{self, EMULATORS, EmulatorSpec},
    esde, paths, quote_win_arg, retroarch,
};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem;

/// `GetDriveTypeW` value for a fixed local disk (never remote/optical/unknown).
const DRIVE_FIXED: u32 = 3;

/// Whether `path` sits on a local fixed drive of this PC, avoiding network shares and
/// removable/sleeping drives during background scans.
pub(super) fn is_local_fixed_drive(path: &Path) -> bool {
    if !paths::is_safe_abs_path(path) || !super::on_this_pc(path) {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
    if !wide.ends_with(&[b'\\' as u16]) {
        wide.push(b'\\' as u16);
    }
    wide.push(0);
    // SAFETY: `wide` is NUL-terminated UTF-16.
    unsafe { FileSystem::GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) == DRIVE_FIXED }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| is_local_fixed_drive(path) && path.is_dir())
}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if !is_local_fixed_drive(&dir) {
            continue;
        }
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_windows_exe(spec_name: &str, names: &[&str], extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in extra_dirs {
        for name in names {
            let candidate = dir.join(spec_name).join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            let flat = dir.join(name);
            if flat.is_file() {
                return Some(flat);
            }
        }
    }
    find_on_path(names)
}

fn config_dirs_for(roots: &[PathBuf], spec: &EmulatorSpec) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in roots {
        for rel in spec.windows_config_dirs {
            let candidate = root.join(rel);
            if is_local_fixed_drive(&candidate) && candidate.is_dir() {
                dirs.push(candidate);
            }
        }
    }
    dirs
}

fn esde_launch(system: &str, rom_path: &Path, exe_roots: &[PathBuf]) -> Option<Launch> {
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
    let exe = find_windows_exe(spec.name, spec.windows_exes, exe_roots)?;
    let mut words: Vec<String> = spec.launch_prefix.iter().map(|s| (*s).to_owned()).collect();
    words.push(quote_win_arg(&rom_path.to_string_lossy()));
    Some(Launch::Program {
        program: exe.to_string_lossy().into_owned(),
        arguments: words.join(" "),
    })
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let appdata = env_dir("APPDATA");
    let local_appdata = env_dir("LOCALAPPDATA");
    let home = env_dir("USERPROFILE");
    let program_files = env_dir("PROGRAMFILES");

    let mut cfg_roots = Vec::new();
    if let Some(dir) = &appdata {
        cfg_roots.push(dir.clone());
    }
    if let Some(dir) = &home {
        cfg_roots.push(dir.join("Documents"));
    }
    if let Some(dir) = &local_appdata {
        cfg_roots.push(dir.clone());
    }

    let mut exe_roots = Vec::new();
    if let Some(dir) = &program_files {
        exe_roots.push(dir.clone());
    }
    if let Some(dir) = &local_appdata {
        exe_roots.push(dir.join("Programs"));
    }

    // RetroArch playlists.
    let mut retro_dirs = Vec::new();
    if let Some(dir) = &appdata {
        retro_dirs.push(dir.join("RetroArch"));
    }
    let default_retro = PathBuf::from(r"C:\RetroArch-Win64");
    if is_local_fixed_drive(&default_retro) {
        retro_dirs.push(default_retro);
    }
    let playlist_dirs: Vec<PathBuf> = retro_dirs.iter().map(|d| d.join("playlists")).collect();
    let core_dirs: Vec<PathBuf> = retro_dirs
        .iter()
        .map(|d| d.join("cores"))
        .filter(|d| is_local_fixed_drive(d) && d.is_dir())
        .collect();
    let thumbs = retro_dirs
        .iter()
        .map(|d| d.join("thumbnails"))
        .find(|d| d.is_dir());
    let retro_exe = find_windows_exe("RetroArch", &["retroarch.exe"], &exe_roots).or_else(|| {
        let fallback = PathBuf::from(r"C:\RetroArch-Win64\retroarch.exe");
        (is_local_fixed_drive(&fallback) && fallback.is_file()).then_some(fallback)
    });
    retroarch::scan_playlists(
        &playlist_dirs,
        retro_exe.as_deref(),
        None,
        &core_dirs,
        thumbs.as_deref(),
        games,
        errors,
    );

    // ES-DE and EmulationStation gamelists.
    let mut gamelist_roots = Vec::new();
    let mut rom_roots = Vec::new();
    let mut media_candidates = Vec::new();
    if let Some(dir) = &home {
        gamelist_roots.push(dir.join("ES-DE/gamelists"));
        gamelist_roots.push(dir.join(".emulationstation/gamelists"));
        rom_roots.push(dir.join("Emulation/roms"));
        rom_roots.push(dir.join("ROMs"));
        media_candidates.push(dir.join("Emulation/tools/downloaded_media"));
        media_candidates.push(dir.join("ES-DE/downloaded_media"));
    }
    let media_root = media_candidates.into_iter().find(|d| d.is_dir());
    esde::scan_gamelists(
        &gamelist_roots,
        &rom_roots,
        media_root.as_deref(),
        games,
        errors,
        |system, rom| esde_launch(system, rom, &exe_roots),
    );

    // Standalone emulators via shared table-driven reader.
    for spec in EMULATORS {
        let exe = find_windows_exe(spec.name, spec.windows_exes, &exe_roots);
        for cfg_dir in config_dirs_for(&cfg_roots, spec) {
            emulators::scan_emulator(spec, &cfg_dir, exe.as_deref(), None, games, errors);
        }
    }
}
