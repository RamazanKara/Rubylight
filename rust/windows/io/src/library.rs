//! Local launcher discovery. Scanning never starts a launcher or changes its files.
use anyhow::{Context, Result};
use butterpollo_session::library::{self, Game, Launch, Source};
pub use butterpollo_session::library::{Discovery, SourceStatus};
#[cfg(test)]
use std::collections::BTreeMap;
use std::{
    borrow::Cow,
    io::Read,
    path::{Path, PathBuf},
};

mod emulators;
mod itch;
mod launchers;
pub(crate) mod registry;
pub(crate) mod store;

#[cfg(test)]
use launchers::gog_registered;

fn bytes(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .with_context(|| format!("Reading {}", path.display()))?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "Launcher record is too large: {}",
        path.display()
    );
    Ok(bytes)
}
/// Windows directory/path length threshold (UTF-16 code units) at which filesystem calls switch
/// to extended-length (`\\?\`) paths to avoid the legacy 260-char `MAX_PATH` limit.
const WINDOWS_EXTENDED_PATH_THRESHOLD: usize = 248;

/// Returns a Windows extended-length (`\\?\` or `\\?\UNC\`) path when `path` is an absolute path
/// at or above [`WINDOWS_EXTENDED_PATH_THRESHOLD`] UTF-16 code units, preserving shorter,
/// relative, or already-prefixed paths unchanged.
///
/// Used only for filesystem API calls (`read_dir`, `symlink_metadata`, `metadata`) so display
/// and launch paths stored on [`Game`] remain clean and unprefixed.
fn fs_path(path: &Path) -> Cow<'_, Path> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    const BS: u16 = b'\\' as u16;
    const FS: u16 = b'/' as u16;
    const COLON: u16 = b':' as u16;
    const QMARK: u16 = b'?' as u16;
    const DOT: u16 = b'.' as u16;
    let is_sep = |unit: u16| unit == BS || unit == FS;

    if path.as_os_str().encode_wide().count() < WINDOWS_EXTENDED_PATH_THRESHOLD {
        return Cow::Borrowed(path);
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.len() >= 4
        && is_sep(wide[0])
        && is_sep(wide[1])
        && (wide[2] == QMARK || wide[2] == DOT)
        && is_sep(wide[3])
    {
        return Cow::Borrowed(path);
    }
    // Windows skips path normalization for `\\?\` paths, so leave paths containing `.` or `..`
    // segments untouched rather than emitting an unnormalized extended-length path.
    let has_dot_segment = wide
        .split(|&unit| is_sep(unit))
        .any(|segment| segment == [DOT] || segment == [DOT, DOT]);
    if has_dot_segment
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Cow::Borrowed(path);
    }

    let push_normalized = |out: &mut Vec<u16>, tail: &[u16]| {
        for &unit in tail {
            if is_sep(unit) {
                if out.last().copied() != Some(BS) {
                    out.push(BS);
                }
            } else {
                out.push(unit);
            }
        }
    };

    // UNC share path: \\server\share\... -> \\?\UNC\server\share\...
    if wide.len() >= 3 && is_sep(wide[0]) && is_sep(wide[1]) && !is_sep(wide[2]) {
        let mut out = Vec::with_capacity(wide.len() + 6);
        out.extend_from_slice(&[BS, BS, QMARK, BS, b'U' as u16, b'N' as u16, b'C' as u16, BS]);
        push_normalized(&mut out, &wide[2..]);
        return Cow::Owned(PathBuf::from(std::ffi::OsString::from_wide(&out)));
    }

    // Drive-letter absolute path: C:\... -> \\?\C:\...
    if wide.len() >= 3
        && wide[0] <= u8::MAX as u16
        && (wide[0] as u8).is_ascii_alphabetic()
        && wide[1] == COLON
        && is_sep(wide[2])
    {
        let mut out = Vec::with_capacity(wide.len() + 4);
        out.extend_from_slice(&[BS, BS, QMARK, BS, wide[0], COLON, BS]);
        push_normalized(&mut out, &wide[3..]);
        return Cow::Owned(PathBuf::from(std::ffi::OsString::from_wide(&out)));
    }

    Cow::Borrowed(path)
}

fn files(folder: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    read_files(folder, errors).unwrap_or_default()
}

/// Only a successful enumeration distinguishes an empty catalog from a missing one.
fn read_files(folder: &Path, errors: &mut Vec<String>) -> Option<Vec<PathBuf>> {
    match std::fs::read_dir(fs_path(folder).as_ref()) {
        Ok(entries) => Some(
            entries
                .filter_map(|entry| match entry {
                    Ok(entry) => Some(folder.join(entry.file_name())),
                    Err(error) => {
                        errors.push(format!("Reading {}: {error}", folder.display()));
                        None
                    }
                })
                .collect(),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            errors.push(format!("Reading {}: {error}", folder.display()));
            None
        }
    }
}
/// Whether `path` sits on a local drive of this PC (never touching network shares as SYSTEM).
pub(super) fn on_this_pc(path: &Path) -> bool {
    butterpollo_session::nucleus::generic::on_this_pc(&path.to_string_lossy()).is_some()
}
fn add(result: Result<Option<Game>>, games: &mut Vec<Game>, errors: &mut Vec<String>) {
    match result {
        Ok(Some(game)) => {
            if game.source == Source::Local || on_this_pc(Path::new(&game.install_dir)) {
                games.extend(game.installed_with_cover());
            } else if game.source != Source::Steam {
                games.push(game.defer());
            }
        }
        Ok(None) => {}
        // With its causes: the outermost context alone names only the record or package.
        Err(error) => errors.push(format!("{error:#}")),
    }
}

const FOLDERS: library::FolderScan = library::FolderScan {
    files: |path, _, errors| files(path, errors),
    fs_path,
    hidden_folder,
    runs: |name, _| name.ends_with(".exe"),
    game_limit: if cfg!(test) { 100 } else { 2000 },
    rom_limit: if cfg!(test) { 100 } else { 10_000 },
};

/// Why a configured game folder cannot be read, if it cannot. The host runs as a
/// service, which does not see the drive letters a user mapped.
fn unreadable_root(root: &Path) -> Option<String> {
    let shown = root.display();
    if !root.is_absolute() {
        return Some(format!("The game folder {shown} is not a full path."));
    }
    let os_root = fs_path(root);
    if os_root.is_dir() {
        return None;
    }
    if os_root.exists() {
        return Some(format!("The game folder {shown} is a file, not a folder."));
    }
    let drive = root.ancestors().last().unwrap_or(root);
    Some(if drive.exists() {
        format!("The game folder {shown} does not exist.")
    } else {
        format!(
            "The game folder {shown} is on a drive the host cannot see. A mapped network drive belongs to one user: enter its network path (\\\\server\\share) instead."
        )
    })
}
/// Folders a drive or a folder of games holds that are not games: hidden and system
/// folders, such as `$RECYCLE.BIN` and `System Volume Information`.
fn hidden_folder(folder: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('$'))
        || std::fs::metadata(fs_path(folder).as_ref())
            .is_ok_and(|metadata| metadata.file_attributes() & HIDDEN_OR_SYSTEM != 0)
}

fn roms(settings: &library::Settings, games: &mut Vec<Game>, errors: &mut Vec<String>) {
    for profile in &settings.rom_profiles {
        if let Some(error) = unreadable_root(&profile.rom_dir) {
            errors.push(format!("{}: {error}", profile.name));
            continue;
        }
        let emulator_available = fs_path(&profile.emulator).is_file();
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
        for folder in files(root, errors) {
            let game = FOLDERS.local_game(settings, &folder, errors);
            add(Ok(game), games, errors);
        }
    }
}

/// Runs `work` in the thread's background mode (lowest CPU, disk and memory priority), so reading
/// a library's files never competes with a running stream. Hold no lock in it: a thread that gets
/// no time would hold up whoever waits for the lock. The mode ends with `work`, also on a panic.
pub fn in_background<T>(work: impl FnOnce() -> T) -> T {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };
    struct Background {
        began: bool,
    }
    impl Drop for Background {
        fn drop(&mut self) {
            if self.began {
                // SAFETY: acts on the current thread's pseudo-handle and takes no pointers.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
                }
            }
        }
    }
    // SAFETY: acts on the current thread's pseudo-handle and takes no pointers. It fails when the
    // thread is in the mode already: the caller's mode then stays until the caller ends it.
    let began =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
    let _background = Background { began };
    work()
}

/// Removable drives can disappear during any part of discovery, including
/// reads of launcher metadata before the installation folder is checked.
fn suppress_media_prompts() -> impl Drop {
    use windows::Win32::System::Diagnostics::Debug::{
        GetThreadErrorMode, SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
    };
    struct Restore(THREAD_ERROR_MODE);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: restore the calling thread's original mode, with no output pointer.
            unsafe {
                let _ = SetThreadErrorMode(self.0, None);
            }
        }
    }
    // SAFETY: only changes this scan thread and leaves its other flags intact.
    unsafe {
        let mode = THREAD_ERROR_MODE(GetThreadErrorMode());
        let _ = SetThreadErrorMode(mode | SEM_FAILCRITICALERRORS, None);
        Restore(mode)
    }
}

pub fn discover(settings: &library::Settings) -> Discovery {
    let _mode = suppress_media_prompts();
    let mut registry_errors = vec![];
    let installs = registry::installed(&mut registry_errors);
    let program_folders = launchers::program_folders();
    let program_data =
        PathBuf::from(std::env::var_os("PROGRAMDATA").unwrap_or_else(|| r"C:\ProgramData".into()));
    Discovery::scan(settings, |status, games| {
        let source = status.source;
        let errors = &mut status.errors;
        if matches!(
            source,
            Source::Battlenet | Source::Ea | Source::Ubisoft | Source::Gog
        ) {
            errors.clone_from(&registry_errors);
        }
        match source {
            Source::Steam => launchers::scan_steam(settings.steam_include_shortcuts, games, errors),
            Source::Epic => launchers::scan_epic(
                &installs,
                &program_data,
                games,
                errors,
                &mut status.signed_out,
            ),
            Source::Battlenet => launchers::scan_battlenet(
                &installs,
                &program_folders,
                &program_data,
                settings
                    .options(source)
                    .is_some_and(|options| !options.sync_all_installed),
                games,
                errors,
            ),
            Source::Ea => launchers::scan_ea(&installs, &program_folders, games, errors),
            Source::Ubisoft => launchers::scan_ubisoft(&installs, games, errors),
            Source::Gog => launchers::scan_gog(&installs, &program_folders, games, errors),
            Source::Local => {
                local(settings, games, errors);
                if settings.emulators_and_itch {
                    itch::discover(games, errors);
                }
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
            Source::Microsoft => {
                // Packages, not the registry: the scan reports its own errors.
                let scan = store::discover();
                status.signed_out = scan.signed_out;
                errors.extend(scan.errors);
                games.extend(scan.games);
                scan.available
            }
        }
    })
}

pub fn launch(
    action: &Launch,
    directory: Option<&Path>,
    elevated: bool,
    environment: &std::collections::BTreeMap<String, String>,
) -> Result<crate::process::Process> {
    use crate::process::{Process, Target, quote};
    let (program, arguments) = match action {
        Launch::Uri { uri } => {
            // A Store or Xbox game starts through the shell by its application id. That is
            // no protocol handler, and the id is checked again since `apps.json` is editable.
            if uri.starts_with("shell:") {
                anyhow::ensure!(
                    library::store_launch_target(uri).is_some(),
                    "{uri:?} is not the launch address of a Microsoft Store or Xbox game."
                );
            } else {
                let scheme = uri.split_once(':').context("Invalid launcher URI")?.0;
                anyhow::ensure!(
                    registry::protocol(scheme),
                    "The {scheme} launcher is unavailable. Install or repair the launcher."
                );
            }
            let program =
                PathBuf::from(std::env::var_os("WINDIR").context("Windows directory unavailable")?)
                    .join("explorer.exe");
            (program, quote(std::ffi::OsStr::new(uri))?)
        }
        Launch::Program { program, arguments } => (PathBuf::from(program), arguments.clone()),
    };
    let line = if arguments.trim().is_empty() {
        quote(program.as_os_str())?
    } else {
        format!("{} {arguments}", quote(program.as_os_str())?)
    };
    // The launcher may already serve other games. Own only the new game
    // processes discovered by the tracker, never the shared launcher job.
    // Never pass `hidden = true`: `STARTF_USESHOWWINDOW` + `SW_HIDE` makes
    // Windows override the child's first `ShowWindow()` call, leaving Qt
    // emulators (such as Eden) and standalone games running with audio but no
    // visible window.
    Process::spawn_command(
        &program,
        &line,
        directory,
        Target::User { elevated },
        environment,
        false,
        true,
    )
}

#[cfg(test)]
mod tests;
