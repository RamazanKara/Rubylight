//! Turn a helper's local error into the fixed refusal that may cross its pipe.
//! Only typed context and Windows status numbers count. Never derive a code
//! from Windows messages, identities, file names or COM diagnostics.

use crate::audio_route::workstation::PinRefusal;
use butterpollo_session::workstation::supervisor::{Refusal, RefusalReason, RefusalStep};

/// A number worth reporting that is not a Windows error, such as the RDP
/// control's disconnect reason.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Number(pub i32);

impl std::fmt::Display for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "status {}", self.0)
    }
}

pub(crate) fn at(step: RefusalStep, detail: &'static str) -> anyhow::Error {
    anyhow::anyhow!(detail).context(step)
}

/// The number named by the code, otherwise the first Windows error.
pub fn status(error: &anyhow::Error) -> Option<i32> {
    if let Some(number) = error.downcast_ref::<Number>() {
        return Some(number.0);
    }
    error.chain().find_map(|cause| {
        if let Some(error) = cause.downcast_ref::<windows::core::Error>() {
            return Some(error.code().0);
        }
        cause.downcast_ref::<std::io::Error>()?.raw_os_error()
    })
}

/// `fallback` applies only if the error names no reason of its own.
pub fn classify(error: &anyhow::Error, fallback: RefusalReason) -> Refusal {
    if let Some(refusal) = error.downcast_ref::<Refusal>() {
        return *refusal;
    }
    Refusal {
        reason: error
            .downcast_ref::<RefusalReason>()
            .copied()
            .unwrap_or(fallback),
        step: error
            .downcast_ref::<RefusalStep>()
            .copied()
            .or_else(|| error.downcast_ref::<PinRefusal>().copied().map(playback)),
        status: status(error),
    }
}

fn playback(refusal: PinRefusal) -> RefusalStep {
    use PinRefusal::*;
    match refusal {
        Com | Watch | Unknown => RefusalStep::PlaybackWatch,
        Inventory => RefusalStep::PlaybackInventory,
        RenderCandidate | CaptureCandidate => RefusalStep::PlaybackMissing,
        DefaultOutput | DefaultMicrophone => RefusalStep::PlaybackDefault,
        SharedContainer | SharedEndpoint | DefaultContainer => RefusalStep::PlaybackShared,
        Notification | UnstableInventory => RefusalStep::PlaybackChanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use windows::Win32::Foundation::E_ACCESSDENIED;

    #[test]
    fn typed_context_survives_private_text_around_it() {
        let windows = windows::core::Error::from_hresult(E_ACCESSDENIED);
        let error = Err::<(), _>(windows)
            .context("C:\\private\\path")
            .context(RefusalStep::CompanionLoad)
            .context(RefusalReason::OwnerSecurityKey)
            .context("private Windows diagnostic")
            .unwrap_err();
        let expected = Refusal {
            status: Some(E_ACCESSDENIED.0),
            ..RefusalReason::OwnerSecurityKey.at(RefusalStep::CompanionLoad)
        };
        assert_eq!(classify(&error, RefusalReason::OwnerControl), expected);
        // Another thread's refusal passes unchanged.
        let nested = anyhow::anyhow!("private").context(expected);
        assert_eq!(classify(&nested, RefusalReason::OwnerControl), expected);
    }

    #[test]
    fn a_named_number_wins_over_a_windows_error() {
        let error = anyhow::Error::from(std::io::Error::from_raw_os_error(4551));
        assert_eq!(status(&error), Some(4551));
        assert_eq!(status(&error.context(Number(2055))), Some(2055));
        assert_eq!(status(&anyhow::anyhow!("status 5")), None);
    }

    #[test]
    fn text_alone_never_names_a_reason_or_step() {
        let error = anyhow::anyhow!("owner_playback/playback_default/5");
        assert_eq!(
            classify(&error, RefusalReason::OwnerControl),
            RefusalReason::OwnerControl.into()
        );
        // Being the PC's default output is one thing, sharing a device with it another (#332).
        for (pin, step) in [
            (PinRefusal::DefaultOutput, RefusalStep::PlaybackDefault),
            (PinRefusal::DefaultContainer, RefusalStep::PlaybackShared),
        ] {
            assert_eq!(
                classify(&pin.into(), RefusalReason::OwnerPlayback),
                RefusalReason::OwnerPlayback.at(step)
            );
        }
    }
}
