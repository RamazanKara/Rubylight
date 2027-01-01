//! Tells Work when the local login is locked. Work isn't available on macOS yet, so nothing
//! watches for it.
use anyhow::{Result, bail};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lock {
    Found,
    Locked(By),
    Unlocked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    Person,
    Itself,
}

#[cfg(not(feature = "test-session-lock"))]
pub struct SessionLockWatch(std::convert::Infallible);
/// Synthetic Work sessions deliver lock events explicitly.
#[cfg(feature = "test-session-lock")]
pub struct SessionLockWatch(std::sync::Mutex<Box<dyn FnMut(Lock) + Send>>);

impl SessionLockWatch {
    pub fn start(_tell: impl FnMut(Lock) + Send + 'static) -> Result<Self> {
        bail!("The second desktop isn't available on macOS yet")
    }
    #[cfg(feature = "test-session-lock")]
    pub fn fixture(tell: impl FnMut(Lock) + Send + 'static) -> Self {
        Self(std::sync::Mutex::new(Box::new(tell)))
    }
    #[cfg(feature = "test-session-lock")]
    pub fn pretend(&self, locked: bool, session: u32, idle: Option<std::time::Duration>) {
        if crate::process::current_session().ok() == Some(session) {
            let lock = match idle {
                _ if !locked => Lock::Unlocked,
                Some(idle) if idle.as_secs() >= 10 => Lock::Locked(By::Itself),
                _ => Lock::Locked(By::Person),
            };
            self.0.lock().unwrap_or_else(|e| e.into_inner())(lock);
        }
    }
}

// The shared Work runtime takes and drops its watch explicitly to stop callbacks.
// The inactive Mac type has the same lifetime contract as a live watcher.
#[cfg(not(feature = "test-session-lock"))]
impl Drop for SessionLockWatch {
    fn drop(&mut self) {
        match self.0 {}
    }
}
