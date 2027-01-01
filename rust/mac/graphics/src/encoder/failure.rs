//! VideoToolbox and CoreVideo errors in words.

use anyhow::{Result, anyhow};

/// The session is gone: the Mac slept, or its video service restarted.
const INVALID_SESSION: i32 = -12903;
const MALFUNCTION: i32 = -12912;
const NOT_AVAILABLE_NOW: i32 = -12915;
const SESSION_MALFUNCTION: i32 = -17691;
const NO_ENCODER: i32 = -12908;

/// What [`check`] says of a session that is gone, whatever it was told before.
#[derive(Debug)]
pub(super) struct Gone(String);

impl std::fmt::Display for Gone {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Gone {}

/// Every failure ends the encoder. The host opens a new one, which starts with a keyframe.
pub(super) fn check(status: i32, doing: &str) -> Result<()> {
    let why = match status {
        0 => return Ok(()),
        INVALID_SESSION => "macOS ended the video encoder, as it does when the Mac sleeps",
        MALFUNCTION | SESSION_MALFUNCTION => "the Mac's video encoder stopped working",
        NOT_AVAILABLE_NOW => "the Mac's video encoder is busy or not available right now",
        NO_ENCODER => "this Mac has no hardware encoder for it",
        _ => return Err(anyhow!("{doing}: VideoToolbox error {status}")),
    };
    let error = format!("{doing}: {why} (VideoToolbox error {status})");
    if status == INVALID_SESSION {
        return Err(Gone(error).into());
    }
    Err(anyhow!(error))
}
