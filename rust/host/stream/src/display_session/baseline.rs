//! The crash-restore baseline journal type alias from `butterpollo-media-policy`.

/// Streams share the saved layout's restoration, backed by the pure crash-restore
/// baseline journal in `butterpollo-media-policy`.
#[cfg(test)]
pub(super) type Baseline<T> = butterpollo_media_policy::display_session_machine::BaselineJournal<T>;
