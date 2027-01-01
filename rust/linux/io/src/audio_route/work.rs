//! What the PC's own sound means for Work on Windows. Here Work has a sound server of its own, so
//! only the shared tests use these.

/// Whether the speakers Work plays into on Windows are there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualSpeakers {
    Ready,
    Off,
    Installable,
    NoSteam,
}

/// The PC's sound as Setup shows it on Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcSound {
    pub streaming: bool,
    pub speakers: Option<String>,
    pub virtual_speakers: VirtualSpeakers,
}
