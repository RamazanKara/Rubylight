//! macOS process, system, network, audio and input services behind the API of `butterpollo-win-io`.
//!
//! What macOS support doesn't cover yet reports itself unavailable. Nothing here pretends to work.
#![cfg(target_os = "macos")]
#![warn(clippy::undocumented_unsafe_blocks)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

pub mod audio;
pub mod audio_app_route;
pub mod audio_party_route;
pub mod audio_route;
pub mod background_write;
pub mod clipboard;
mod core_audio;
pub mod crash;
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
pub mod permission;
pub mod playcaddy;
pub mod playnite;
pub mod power;
pub mod process;
pub mod registry_settings;
pub mod rtss;
pub mod service;
pub mod session_end;
pub mod session_lock;
#[path = "../../../linux/io/src/shared_folder.rs"]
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

/// The folder this login's sockets and locks live in, made on first use. Only its owner may look
/// inside. It is in the per-user folder macOS keeps outside the one it cleans, and its path is
/// short, because a socket's may have 103 bytes.
pub fn runtime_dir() -> anyhow::Result<std::path::PathBuf> {
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, MetadataExt},
    };
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut name = [0u8; 1024];
    // SAFETY: confstr writes at most the buffer's length and answers the length it needs, with
    // the ending zero.
    let used = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_DIR,
            name.as_mut_ptr().cast(),
            name.len(),
        )
    };
    let dir = if (2..=name.len()).contains(&used) {
        std::path::PathBuf::from(std::ffi::OsString::from_vec(name[..used - 1].to_vec()))
            .join("rubylight")
    } else {
        std::env::temp_dir().join(format!("rubylight-{uid}"))
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    anyhow::ensure!(
        dir.is_absolute()
            && std::fs::symlink_metadata(&dir)
                .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0),
        "no private runtime directory at {}",
        dir.display()
    );
    Ok(dir)
}
