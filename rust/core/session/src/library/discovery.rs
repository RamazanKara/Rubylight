//! Shared library scan results and bounded walks of game and ROM folders.
use super::{
    Game, LOCAL_SKIPPED_FOLDERS, Program, RomProfile, Settings, Source, folder_key, rom_game,
};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct SourceStatus {
    pub source: Source,
    pub name: &'static str,
    pub state: &'static str,
    pub errors: Vec<String>,
    /// Windows named no signed-in user, so the source's games were not read (Microsoft Store
    /// and Xbox, or per-user Epic Games Launcher at the sign-in screen): [`Discovery::skipped`],
    /// not "not installed".
    #[serde(skip)]
    pub signed_out: bool,
}
impl SourceStatus {
    /// A missing Epic protocol registration makes the launcher unavailable. An
    /// empty scan then cannot establish that its games have been uninstalled.
    pub fn read_for_sync(&self) -> bool {
        !self.signed_out
            && !matches!(self.state, "error" | "disabled")
            && (self.source != Source::Epic || self.state == "available")
    }
}

pub struct Discovery {
    pub sources: Vec<SourceStatus>,
    pub games: Vec<Game>,
    /// Kept separate from discovery, explicit imports and installed-game reporting.
    pub deferred: Vec<Game>,
}

impl Game {
    /// Keep the identity for reconciliation without offering a launch or import.
    pub fn defer(mut self) -> Self {
        self.deferred = true;
        self.launch = None;
        self.cover = None;
        self.cover_url = None;
        self.unavailable_reason = Some("The installation is incomplete or inaccessible.".into());
        self
    }

    /// Keep store manifests through an offline drive. Folder scans have no
    /// independent record, and Steam has its own installation checks.
    pub fn installed_with_cover(self) -> Option<Self> {
        self.installed_on(|path| path.metadata().map(|m| m.is_dir()))
    }

    pub(super) fn installed_on(
        mut self,
        is_dir: impl Fn(&Path) -> io::Result<bool>,
    ) -> Option<Self> {
        if self.deferred {
            return Some(self);
        }
        if self.source == Source::Emulator && self.install_dir.is_empty() {
            return Some(self);
        }
        let folder = Path::new(&self.install_dir);
        match is_dir(folder) {
            Ok(true) => {}
            _ if matches!(self.source, Source::Local | Source::Steam) => return None,
            // A stale manifest proves nothing if the folder could not be
            // inspected. Even NotFound can mean the drive is disconnected.
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && folder.is_absolute()
                    && folder
                        .ancestors()
                        .last()
                        .is_some_and(|root| matches!(is_dir(root), Ok(true))) =>
            {
                return None;
            }
            _ => return Some(self.defer()),
        }
        if self.cover.is_none() {
            self.cover = ["cover.png", "cover.jpg", "folder.jpg"]
                .iter()
                .map(|file| folder.join(file))
                .find(|file| file.is_file());
        }
        Some(self)
    }
}

impl Discovery {
    /// Scan enabled sources in display order. A launcher can return games even on a partial scan.
    pub fn scan(
        settings: &Settings,
        mut read: impl FnMut(&mut SourceStatus, &mut Vec<Game>) -> bool,
    ) -> Self {
        let mut sources = Vec::with_capacity(Source::ALL.len());
        let mut games = Vec::new();
        for source in Source::ALL {
            let mut status = SourceStatus {
                source,
                name: source.name(),
                state: "disabled",
                errors: vec![],
                signed_out: false,
            };
            if settings.enabled(source) {
                let available = read(&mut status, &mut games);
                status.state = if !status.errors.is_empty() {
                    tracing::warn!(source = source.key(), errors = ?status.errors, "the launcher scan is incomplete");
                    "error"
                } else if available {
                    "available"
                } else {
                    "unavailable"
                };
            }
            sources.push(status);
        }
        let deferred = games.extract_if(.., |game| game.deferred).collect();
        Self {
            sources,
            deferred,
            games: super::finish(games),
        }
    }

    /// Only reconciliation sees deferred records. A complete copy takes precedence.
    pub fn into_sync_games(mut self) -> Vec<Game> {
        if self.deferred.is_empty() {
            return self.games;
        }
        self.deferred.append(&mut self.games);
        self.deferred
    }

    /// The sources the scan did not read: turned off in the settings, or not readable while no
    /// user is signed in ([`Self::signed_out`]).
    pub fn skipped(&self) -> impl Iterator<Item = Source> + '_ {
        self.sources
            .iter()
            .filter(|status| status.state == "disabled" || status.signed_out)
            .map(|status| status.source)
    }
    /// The sources not read because Windows named no signed-in user: their games keep the state
    /// an earlier scan found (`Scan::carrying`).
    pub fn signed_out(&self) -> impl Iterator<Item = Source> + '_ {
        self.sources
            .iter()
            .filter(|status| status.signed_out)
            .map(|status| status.source)
    }
}

/// The hosts walk folders in the same order, but use different paths, file filters and limits.
pub struct FolderScan {
    pub files: fn(&Path, usize, &mut Vec<String>) -> Vec<PathBuf>,
    pub fs_path: fn(&Path) -> Cow<'_, Path>,
    pub hidden_folder: fn(&Path) -> bool,
    pub runs: fn(&str, &fs::Metadata) -> bool,
    pub game_limit: usize,
    pub rom_limit: usize,
}

/// Maximum subdirectory nesting scanned when a ROM profile enables recursive scanning.
const ROM_MAX_DEPTH: usize = 6;
/// Maximum per-profile skip warnings emitted into `butterpollo.log` so unreadable trees do not spam.
const ROM_SKIP_WARN_LIMIT: usize = 20;

/// Result of inspecting a single filesystem entry during a ROM folder scan.
#[derive(Debug, PartialEq, Eq)]
enum RomEntryKind {
    /// Regular file, or a symlink/reparse point resolving to a regular file.
    File,
    /// Regular directory (never a symlink) that may be recursed into.
    Directory,
    /// Symlink or junction resolving to a directory (never recursed into).
    LinkedDirectory,
    /// Non-file, non-directory entry (or an unrelated symlink/reparse point).
    Other,
}

/// Classifies a ROM folder entry from its `symlink_metadata` flags, resolving file symlinks
/// via `follow` while never turning symlinked directories into recursable [`RomEntryKind::Directory`].
fn classify_rom_entry<F>(
    is_symlink: bool,
    is_dir: bool,
    is_file: bool,
    matches_extension: bool,
    follow: F,
) -> io::Result<RomEntryKind>
where
    F: FnOnce() -> io::Result<(bool, bool)>,
{
    if !is_symlink {
        if is_dir {
            return Ok(RomEntryKind::Directory);
        }
        if is_file {
            return Ok(RomEntryKind::File);
        }
    }
    if !matches_extension {
        return Ok(RomEntryKind::Other);
    }
    let (target_is_file, target_is_dir) = follow()?;
    Ok(if target_is_file {
        RomEntryKind::File
    } else if target_is_dir {
        RomEntryKind::LinkedDirectory
    } else {
        RomEntryKind::Other
    })
}

impl FolderScan {
    /// List programs up to two folders deep, top first, without following links.
    /// The flag tells the caller whether the entry limit cut the search short.
    pub fn programs(&self, folder: &Path, errors: &mut Vec<String>) -> (Vec<Program>, bool) {
        let limit = self.game_limit;
        let mut found = vec![];
        let mut pending = VecDeque::from([(PathBuf::new(), 0)]);
        let mut seen = 0;
        while let Some((relative, depth)) = pending.pop_front() {
            for path in (self.files)(&folder.join(&relative), limit + 1 - seen, errors) {
                seen += 1;
                if seen > limit {
                    return (found, true);
                }
                let (Some(name), Ok(metadata)) = (
                    path.file_name(),
                    fs::symlink_metadata((self.fs_path)(&path).as_ref()),
                ) else {
                    continue;
                };
                let lower = name.to_string_lossy().to_lowercase();
                let relative = relative.join(name);
                if metadata.is_dir() {
                    if depth < 2 && !LOCAL_SKIPPED_FOLDERS.contains(&lower.as_str()) {
                        pending.push_back((relative, depth + 1));
                    }
                } else if metadata.is_file() && (self.runs)(&lower, &metadata) {
                    found.push(Program {
                        path: relative,
                        size: metadata.len(),
                    });
                }
            }
        }
        (found, false)
    }

    /// Pick one game per visible, included subfolder. Top folders are read first, so
    /// reaching the limit only leaves the choice unresolved if no program was found.
    pub fn local_game(
        &self,
        settings: &Settings,
        folder: &Path,
        errors: &mut Vec<String>,
    ) -> Option<Game> {
        if !folder.is_dir() || (self.hidden_folder)(folder) || settings.excluded(folder) {
            return None;
        }
        let (found, cut_short) = self.programs(folder, errors);
        let game = super::local(folder, &found);
        if cut_short {
            let limit = self.game_limit;
            if game.is_none() {
                errors.push(format!(
                    "No game program is among the first {limit} files in {}.",
                    folder.display()
                ));
            } else {
                tracing::debug!(folder = %folder.display(), "the game folder scan read only its first {limit} files");
            }
        }
        game
    }

    /// Per-ROM sidecar cover next to a ROM file (`<stem>.{png,jpg,jpeg}`), or
    /// `cover.{png,jpg,jpeg}` / `folder.{png,jpg,jpeg}` when the ROM sits inside a
    /// dedicated subfolder below `rom_root` (never inheriting from the shared root).
    fn rom_sidecar_cover(&self, rom_path: &Path, rom_root: &Path) -> Option<PathBuf> {
        let parent = rom_path.parent()?;
        let stem = rom_path.file_stem()?.to_string_lossy();
        if let Some(exact) = ["png", "jpg", "jpeg"]
            .into_iter()
            .map(|ext| parent.join(format!("{stem}.{ext}")))
            .find(|candidate| (self.fs_path)(candidate).is_file())
        {
            return Some(exact);
        }
        let in_subfolder =
            folder_key(&parent.to_string_lossy()) != folder_key(&rom_root.to_string_lossy());
        if !in_subfolder {
            return None;
        }
        [
            "cover.png",
            "cover.jpg",
            "cover.jpeg",
            "folder.png",
            "folder.jpg",
            "folder.jpeg",
        ]
        .into_iter()
        .map(|name| parent.join(name))
        .find(|candidate| (self.fs_path)(candidate).is_file())
    }

    /// Scan one validated ROM root. Follow matching file links but never recurse into directory links.
    pub fn roms(
        &self,
        profile: &RomProfile,
        emulator_available: bool,
        games: &mut Vec<Game>,
        errors: &mut Vec<String>,
    ) {
        if !emulator_available {
            errors.push(format!(
                "{}: Emulator executable was not found: {}",
                profile.name,
                profile.emulator.display()
            ));
        }
        let limit = self.rom_limit;
        let mut pending = VecDeque::from([(profile.rom_dir.clone(), 0usize)]);
        let mut seen = 0usize;
        let mut skipped_warnings = 0usize;
        let mut unread = false;
        'scan: while let Some((dir, depth)) = pending.pop_front() {
            for path in (self.files)(&dir, limit + 1 - seen, errors) {
                seen += 1;
                if seen > limit {
                    break 'scan;
                }
                let mut warn_skip = |message: &'static str, error: Option<&io::Error>| {
                    // A missing file or dangling link is gone. Other read errors block pruning.
                    unread |= error.is_some_and(|e| e.kind() != io::ErrorKind::NotFound);
                    skipped_warnings += 1;
                    if skipped_warnings <= ROM_SKIP_WARN_LIMIT {
                        let profile = &profile.name;
                        if let Some(error) = error {
                            tracing::warn!(profile, path = %path.display(), %error, "{message}");
                        } else {
                            tracing::warn!(profile, path = %path.display(), "{message}");
                        }
                    }
                };
                let os_path = (self.fs_path)(&path);
                let metadata = match fs::symlink_metadata(os_path.as_ref()) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        warn_skip(
                            "skipping unreadable entry during ROM folder scan",
                            Some(&error),
                        );
                        continue;
                    }
                };
                let matches_ext = profile.matches_extension(&path);
                let kind = match classify_rom_entry(
                    metadata.file_type().is_symlink(),
                    metadata.is_dir(),
                    metadata.is_file(),
                    matches_ext,
                    || {
                        let target = fs::metadata(os_path.as_ref())?;
                        Ok((target.is_file(), target.is_dir()))
                    },
                ) {
                    Ok(kind) => kind,
                    Err(error) => {
                        warn_skip("skipping broken or unreadable ROM symlink", Some(&error));
                        continue;
                    }
                };
                match kind {
                    RomEntryKind::File if matches_ext => {
                        if let Some(mut game) = rom_game(profile, &path, emulator_available) {
                            game.cover = self.rom_sidecar_cover(&path, &profile.rom_dir);
                            games.push(game);
                        }
                    }
                    RomEntryKind::Directory => {
                        if matches_ext {
                            warn_skip(
                                "skipping directory matching ROM extension (split ROM folder is a directory, not a single file)",
                                None,
                            );
                        }
                        if profile.recursive
                            && depth < ROM_MAX_DEPTH
                            && !(self.hidden_folder)(&path)
                        {
                            pending.push_back((path, depth + 1));
                        }
                    }
                    RomEntryKind::LinkedDirectory => {
                        warn_skip(
                            "skipping symlink or junction matching ROM extension that points to a directory",
                            None,
                        );
                    }
                    RomEntryKind::Other if matches_ext => {
                        warn_skip(
                            "skipping ROM entry whose target is not a regular file",
                            None,
                        );
                    }
                    RomEntryKind::File | RomEntryKind::Other => {}
                }
            }
        }
        if skipped_warnings > ROM_SKIP_WARN_LIMIT {
            tracing::warn!(
                profile = %profile.name,
                folder = %profile.rom_dir.display(),
                suppressed = skipped_warnings - ROM_SKIP_WARN_LIMIT,
                "suppressed additional ROM folder scan warnings"
            );
        }
        // An error keeps the sync from removing the games the scan did not get to.
        if seen > limit {
            errors.push(format!(
                "{}: Only the first {limit} entries of {} were read",
                profile.name,
                profile.rom_dir.display()
            ));
        }
        if unread {
            errors.push(format!(
                "{}: Some entries of {} could not be read",
                profile.name,
                profile.rom_dir.display()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn discovery_skips_disabled_launchers_and_separates_errors_from_sign_out() {
        use super::{Discovery, Settings, Source};
        let settings = Settings {
            steam: false,
            ..Default::default()
        };
        let scan = Discovery::scan(&settings, |status, _| {
            assert!(settings.enabled(status.source));
            match status.source {
                Source::Epic => status.errors.push("unreadable entry".into()),
                Source::Microsoft => status.signed_out = true,
                _ => {}
            }
            status.source != Source::Microsoft
        });
        let state = |source| {
            scan.sources
                .iter()
                .find(|s| s.source == source)
                .unwrap()
                .state
        };
        assert_eq!(state(Source::Steam), "disabled");
        assert_eq!(state(Source::Epic), "error");
        assert_eq!(state(Source::Microsoft), "unavailable");
        assert_eq!(scan.signed_out().collect::<Vec<_>>(), [Source::Microsoft]);
    }

    #[test]
    fn classify_rom_entry_follows_file_symlinks_but_never_directory_symlinks() {
        use super::{RomEntryKind, classify_rom_entry};

        let unreachable = || -> std::io::Result<(bool, bool)> {
            panic!("follow() must not be called for this entry");
        };

        assert_eq!(
            classify_rom_entry(false, false, true, true, unreachable).unwrap(),
            RomEntryKind::File
        );
        assert_eq!(
            classify_rom_entry(false, true, false, false, unreachable).unwrap(),
            RomEntryKind::Directory
        );
        assert_eq!(
            classify_rom_entry(false, true, false, true, unreachable).unwrap(),
            RomEntryKind::Directory
        );
        // Unrelated symlink (non-matching extension) is never followed.
        assert_eq!(
            classify_rom_entry(true, false, false, false, unreachable).unwrap(),
            RomEntryKind::Other
        );
        // Matching file symlink resolves to File.
        assert_eq!(
            classify_rom_entry(true, false, false, true, || Ok((true, false))).unwrap(),
            RomEntryKind::File
        );
        // Matching directory symlink resolves to LinkedDirectory (never recursed).
        assert_eq!(
            classify_rom_entry(true, false, false, true, || Ok((false, true))).unwrap(),
            RomEntryKind::LinkedDirectory
        );
        // Broken symlink matching a ROM extension propagates the OS error for warning.
        let err = classify_rom_entry(true, false, false, true, || {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "dangling symlink",
            ))
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);

        // Non-symlink reparse point (e.g. NTFS junction) follows target safely without recursing.
        assert_eq!(
            classify_rom_entry(false, false, false, true, || Ok((false, true))).unwrap(),
            RomEntryKind::LinkedDirectory
        );
        assert_eq!(
            classify_rom_entry(false, false, false, true, || Ok((true, false))).unwrap(),
            RomEntryKind::File
        );
    }
}
