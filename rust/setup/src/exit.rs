//! Setup's exit codes for the refusals a package manager can explain. winget and Chocolatey run
//! setup without a window and only see the code (`EXIT_CODES` in rust/release/packages.py).

/// Another streaming host is installed and nobody chose what happens to it.
pub const OTHER_HOST: i32 = 4;
/// Rubylight is streaming or cannot say that it is not, or a game or Work is still open.
pub const STREAMING: i32 = 5;
/// No graphics card here can encode a stream.
pub const NO_ENCODER: i32 = 6;

/// A refusal with its own exit code.
#[derive(Debug)]
struct Refused {
    code: i32,
    text: String,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for Refused {}

pub fn streaming() -> anyhow::Error {
    anyhow::Error::new(Refused {
        code: STREAMING,
        text: "Disconnect all streams and close games started from Moonlight before installing, then run setup again. Nothing has been changed.".into(),
    })
}
/// No device streams, but the host reports that something is open.
pub fn still_open() -> anyhow::Error {
    anyhow::Error::new(Refused {
        code: STREAMING,
        text: "No device is streaming, but Rubylight reports that a game or the second desktop is still open on this PC. Save your work and close it, then run setup again. If nothing is open, add --end-streams: Rubylight 8.0 can report this by mistake after a second desktop check that failed. Nothing has been changed.".into(),
    })
}
pub fn other_host(names: &str) -> anyhow::Error {
    anyhow::Error::new(Refused {
        code: OTHER_HOST,
        text: format!(
            "{names} is installed on this PC. Add --side-by-side to keep it and install Rubylight alongside, or --replace-host to uninstall it and import its settings. Nothing has been changed."
        ),
    })
}
/// The code of an installation that failed with `error`: 1 unless it has its own.
pub fn code(error: &anyhow::Error) -> i32 {
    error
        .chain()
        .find_map(|cause| {
            cause
                .downcast_ref::<Refused>()
                .map(|refused| refused.code)
                .or_else(|| {
                    cause
                        .is::<crate::encoder_gpu::Refusal>()
                        .then_some(NO_ENCODER)
                })
        })
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn a_refusal_keeps_its_code_through_added_context() {
        assert_eq!(code(&streaming()), STREAMING);
        assert_eq!(code(&still_open()), STREAMING);
        assert_eq!(code(&other_host("Sunshine")), OTHER_HOST);
        let wrapped = Err::<(), _>(streaming()).context("installing").unwrap_err();
        assert_eq!(code(&wrapped), STREAMING);
        let gpu = anyhow::Error::new(crate::encoder_gpu::Refusal::NoGpu);
        assert_eq!(code(&gpu), NO_ENCODER);
        assert_eq!(code(&anyhow::anyhow!("the disk is full")), 1);
    }
}
