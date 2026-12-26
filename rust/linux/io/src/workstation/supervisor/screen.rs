//! What Xwayland draws a private desktop on, so that the graphics card does the drawing: the
//! smallest Wayland compositor there can be. It has one client, shows nothing and never looks at a
//! picture. It names the card and its memory layouts, says when the next picture is due and gives
//! back the buffers.
//!
//! It is a process of its own. A driver that crashes here takes this desktop's X server with it,
//! not the owner that starts another one.
mod layouts;
mod server;

use anyhow::{Context, Result, ensure};
use std::{
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
};

pub(super) const SCREEN: &str = "--work-private-screen";

/// The arguments after [`SCREEN`]: the card's render node and the pictures a second.
pub(super) fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let node = PathBuf::from(args.next().context("missing graphics card")?);
    let fps: u32 = args
        .next()
        .and_then(|fps| fps.to_str()?.parse().ok())
        .context("missing frame rate")?;
    ensure!(args.next().is_none() && (1..=240).contains(&fps));
    super::card::only_one_in_reach()?;
    super::sandbox::protect()?;
    let client: OwnedFd = std::io::stdin().as_fd().try_clone_to_owned()?;
    server::serve(UnixStream::from(client), &node, fps)
}
