//! The Steam client: where it is, whether it runs, and the user's artwork.
use std::path::{Path, PathBuf};

pub mod account;
/// Which of its two interfaces Steam shows is not read on macOS: a stream of it ends by hand.
pub mod interface {
    #[derive(Default)]
    pub struct Interface {}
    impl Interface {
        pub fn look(&mut self) -> Option<butterpollo_session::steam_big_picture::entry::Look> {
            None
        }
    }
}

/// The names of the client's process and of those that show its pages.
const CLIENT: &str = "steam_osx";
const HELPER: &str = "Steam Helper";

/// Whether the Steam client runs, so that a `steam://` command never starts it by accident.
pub fn is_running() -> bool {
    crate::process::session_processes().is_ok_and(|list| list.iter().any(|p| p.name == CLIENT))
}
/// The user's Steam data folder.
pub fn roots() -> Vec<PathBuf> {
    crate::user_folder::application_support()
        .and_then(|folder| folder.join("Steam").canonicalize().ok())
        .filter(|root| root.join("steamapps").is_dir())
        .into_iter()
        .collect()
}
pub fn as_session_user_strict<T>(work: impl FnOnce() -> T) -> Option<T> {
    Some(work())
}
fn open_artwork(path: &Path, max_bytes: u64) -> Option<(std::fs::File, std::fs::Metadata)> {
    let root = std::fs::File::open("/").ok()?;
    let relative = path.strip_prefix("/").ok()?.to_str()?;
    let file = crate::user_folder::open_below(&root, &[relative], libc::O_RDONLY).ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.len() <= max_bytes).then_some((file, meta))
}
/// `(size, modified_unix_secs)` of a local artwork file; links and oversized files are refused.
pub fn stat_user_artwork(path: &Path, max_bytes: u64) -> Option<(u64, u64)> {
    let (_, meta) = open_artwork(path, max_bytes)?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Some((meta.len(), modified))
}
pub fn read_user_artwork(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let (file, _) = open_artwork(path, max_bytes)?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max_bytes).then_some(bytes)
}
