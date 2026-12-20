//! Keeps this PC awake during a stream: the desktop does not see the client's input, so it would
//! suspend the PC in the middle of a game.

use anyhow::{Context, Result};
use std::process::{Child, Command, Stdio};

/// Holds off suspending until dropped, or until this program ends for whatever reason.
pub(crate) struct Awake(Child);

impl Awake {
    pub(crate) fn new() -> Result<Self> {
        // `cat` ends when its input closes, and the lock with it.
        Command::new("systemd-inhibit")
            .args(["--no-ask-password", "--what=idle:sleep", "--mode=block"])
            .args(["--who=Rubylight", "--why=A game is being streamed", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map(Self)
            .context("could not start systemd-inhibit")
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // Closes its input first.
        if let Err(error) = self.0.wait() {
            tracing::warn!("the lock that keeps this PC awake: {error}");
        }
    }
}
