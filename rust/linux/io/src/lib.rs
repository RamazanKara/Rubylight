//! Linux audio, input, process lifecycle, launchers, networking and system I/O, behind the API of
//! `butterpollo-win-io`.
#![cfg(target_os = "linux")]
#![warn(clippy::undocumented_unsafe_blocks)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

pub mod audio;
pub mod audio_app_route;
pub mod audio_party_route;
pub mod audio_route;
pub mod background_write;
pub mod clipboard;
pub mod crash;
pub mod dbus;
pub mod files;
pub mod firewall;
pub mod hotkey;
pub mod input;
pub mod ipc;
pub mod keylayout;
pub mod launcher;
pub mod library;
pub mod limiter;
pub mod local_input;
pub mod local_time;
pub mod lossless;
pub mod mic;
pub mod net;
pub mod nucleus;
pub mod os;
pub mod os_helpers;
pub mod pairing_popup;
#[cfg(test)]
#[path = "../../../windows/io/src/per_test.rs"]
mod per_test;
pub mod playcaddy;
pub mod playnite;
pub mod power;
pub mod process;
mod pw;
pub mod registry_settings;
pub mod rtss;
pub mod sched;
pub mod service;
pub mod session_end;
pub mod session_lock;
pub mod shared_folder;
pub mod steam;
pub mod text_focus;
pub mod tray;
pub mod usbip_doctor;
pub mod user_folder;
pub mod wake;
pub mod wifi_scan;
pub mod window_list;
pub mod window_placement;
pub mod workstation;

pub use rubylight_linux_desktop::game_mode;

/// The host's folder for sockets, locks and other state that ends with the login:
/// `$XDG_RUNTIME_DIR/rubylight`, or a private folder under the temporary one.
pub fn runtime_dir() -> anyhow::Result<std::path::PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let private = |path: &std::path::Path| {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0)
    };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|base| base.is_absolute() && private(base))
        .map_or_else(
            || std::env::temp_dir().join(format!("rubylight-{uid}")),
            |base| base.join("rubylight"),
        );
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    anyhow::ensure!(
        dir.is_absolute() && private(&dir),
        "no private runtime directory at {}",
        dir.display()
    );
    Ok(dir)
}
