//! Process creation with ownership of everything a command started, inspection, and control.
//!
//! Windows' job object is a cgroup of its own below the host's delegated one where systemd gives
//! the host one, and otherwise an environment marker every descendant inherits.

mod addresses;
pub mod boot;
mod control;
pub(crate) mod early_controllers;
mod inspect;
mod job;
mod seat;
mod security;
mod session;
mod spawn;
pub mod suspend;
pub mod suspend_watch;

pub(crate) use control::Event;
pub use control::{CommandCancellation, HostShutdown, StopSignal, request_stop};
pub use inspect::{
    PinnedProcess, PinnedProcess as AudioProcess, Usage, adopt_games_folders, command_arguments,
    command_target, creation_time, environment_of, find_program, image_path, now, processes,
    session_processes, shell_command, steam_command, stop_processes, usage,
};
pub(crate) use inspect::{belongs_to, environment, quoted, variable, words};
pub(crate) use inspect::{pidfd, pids, started_unix_secs, stat, wait_fd};
pub use job::Group;
pub use rubylight_linux_desktop::gamescope;
pub use seat::*;
pub use security::*;
pub use session::*;
pub use spawn::{PipedChild, Process, gamescope_available, user_environment};

use std::path::Path;

/// Whether `path` is an existing directory for the signed-in user, who is this process's user.
pub fn directory_exists(path: &Path, _elevated: bool) -> bool {
    path.is_dir()
}

pub fn create_dir_all_for_user(path: &Path, _elevated: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}
