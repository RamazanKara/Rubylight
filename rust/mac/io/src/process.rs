//! Process creation with ownership of everything a command started, inspection, and control.
//!
//! macOS has neither job objects nor cgroups. A command's processes are found by the login
//! session it starts in, by the kernel's record of who started whom, and by an environment marker
//! ([`job`]).

mod control;
mod handle;
mod inspect;
mod job;
mod launch;
mod seat;
mod security;
mod session;
mod spawn;
pub mod suspend;
pub mod suspend_watch;

pub use control::{CommandCancellation, HostShutdown, StopSignal, request_stop};
pub use inspect::{
    PinnedProcess, PinnedProcess as AudioProcess, Usage, command_arguments, command_target,
    creation_time, environment_of, find_program, image_path, now, processes, session_processes,
    shell_command, stop_processes, usage,
};
pub(crate) use inspect::{bundle_program, environment, record, variable, words};
pub use job::Group;
pub use seat::*;
pub use security::*;
pub use session::*;
pub use spawn::{PipedChild, Process, user_environment};

use std::path::Path;

/// Whether `path` is an existing directory for the signed-in user, who is this process's user.
pub fn directory_exists(path: &Path, _elevated: bool) -> bool {
    path.is_dir()
}

pub fn create_dir_all_for_user(path: &Path, _elevated: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}
