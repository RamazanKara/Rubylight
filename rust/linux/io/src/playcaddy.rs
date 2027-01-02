//! PlayCaddy is a Windows launcher and is not available on Linux.
use anyhow::{Result, bail};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const PROCESS: &str = "PlayCaddy.exe";
pub use crate::process::session_processes;

pub fn running_checked() -> Result<Option<(u32, PathBuf)>> {
    Ok(None)
}
pub fn running() -> Option<(u32, PathBuf)> {
    None
}
pub fn executable(_dir: &Path) -> Option<PathBuf> {
    None
}
pub fn install_dir(_state: &Path) -> Option<PathBuf> {
    None
}
pub fn installation_found(_state: &Path, _running: Option<&Path>) -> Option<bool> {
    Some(false)
}
pub fn launch(
    _program: &Path,
    _args: &[&str],
    _environment: &BTreeMap<String, String>,
) -> Result<()> {
    bail!("PlayCaddy needs Windows and is not available on Linux")
}
pub fn data_dir(_program: &Path) -> Option<String> {
    None
}
pub fn launch_fullscreen(
    _program: &Path,
    _data_dir: Option<&str>,
    _environment: &BTreeMap<String, String>,
) -> Result<()> {
    bail!("PlayCaddy needs Windows and is not available on Linux")
}
pub fn launch_desktop(
    _program: &Path,
    _data_dir: Option<&str>,
    _environment: &BTreeMap<String, String>,
) -> Result<()> {
    bail!("PlayCaddy needs Windows and is not available on Linux")
}
pub fn can_restore_desktop() -> bool {
    false
}
pub fn shutting_down() -> bool {
    false
}
pub fn menu_visible(_pid: u32) -> bool {
    false
}
pub fn focus_menu(_pid: u32) -> bool {
    false
}
