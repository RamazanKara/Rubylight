//! Process and display identities of one private Work desktop.
use crate::process::PinnedProcess;
use anyhow::{Result, ensure};
use rubylight_linux_desktop::x11::PrivateDisplay;
use std::{
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

mod application;
pub use application::{ApprovedExecutable, BoundProcess, PlaybackSource, PreparedApplication};
pub(crate) use application::{RUN_APPROVED, run_approved};
mod display;
pub use display::{ChildDisplayPin, ResizeDesktopObservation};

mod input;
pub use input::{FocusPin, WindowInput, stop_of};
mod modifiers;

mod window;
pub use window::{ApplicationWindows, BoundWindow};

/// Shared by the capture and input pins. Losing the display, window manager
/// or host ends this generation even if the same names come back.
#[derive(Clone)]
pub struct WorkerIdentity {
    display: PrivateDisplay,
    retired: Arc<AtomicBool>,
    manager: Option<PinnedProcess>,
    children: Arc<Mutex<Vec<Child>>>,
}
impl WorkerIdentity {
    pub(crate) fn new(display: PrivateDisplay, retired: Arc<AtomicBool>) -> Self {
        Self {
            display,
            retired,
            manager: None,
            children: Default::default(),
        }
    }
    pub(crate) fn managed_by(mut self, manager: PinnedProcess) -> Self {
        self.manager = Some(manager);
        self
    }
    pub fn window_manager(&self) -> Option<u32> {
        self.manager.as_ref().map(|p| p.identity.pid)
    }
    pub fn display(&self) -> &PrivateDisplay {
        &self.display
    }

    pub fn recheck(&self) -> Result<()> {
        ensure!(
            !self.retired.load(Ordering::Acquire)
                && self.manager.as_ref().is_none_or(PinnedProcess::alive),
            "the workstation closed"
        );
        self.display.check()
    }
    pub(crate) fn reap(&self) {
        self.children
            .lock()
            .unwrap()
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }
    pub fn refusal(_error: &anyhow::Error) -> Option<&'static str> {
        None
    }
}
