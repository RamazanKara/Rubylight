//! Raises the nice value of the latency-critical threads (video and audio capture, encode and send).
//!
//! Written for the Linux host, not ported. A negative nice is set with `setpriority` on the calling
//! thread's own TID, which Linux treats per thread. Real-time classes (`SCHED_FIFO`/`RR`) are never
//! used: they can starve the game and the `sched_ext` schedulers may demote them. Raising needs
//! `CAP_SYS_NICE` (the systemd unit's `AmbientCapabilities=`) or an `RLIMIT_NICE` that allows it.

use std::{
    fmt,
    str::FromStr,
    sync::{Once, OnceLock},
};

/// A nice value, restricted to what Linux accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Nice(i8);

impl Nice {
    const MIN: i8 = -20;
    const MAX: i8 = 19;
    /// Enough to win against the game's threads without reaching the kernel's own.
    const DEFAULT: Self = Self(-10);

    pub(crate) fn new(value: i8) -> Option<Self> {
        (Self::MIN..=Self::MAX)
            .contains(&value)
            .then_some(Self(value))
    }

    pub(crate) const fn get(self) -> i8 {
        self.0
    }
}

impl fmt::Display for Nice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What `--thread-priority` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Setting {
    /// Raise to the default only when this process has `CAP_SYS_NICE`.
    #[default]
    Auto,
    Off,
    /// Try this value whether or not the capability seems present.
    Fixed(Nice),
}

impl FromStr for Setting {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "auto" => Ok(Self::Auto),
            "off" => Ok(Self::Off),
            _ => text
                .parse::<i8>()
                .ok()
                .and_then(Nice::new)
                .map(Self::Fixed)
                .ok_or("--thread-priority needs auto, off or a nice value from -20 to 19"),
        }
    }
}

static SETTING: OnceLock<Setting> = OnceLock::new();
static FAILED: Once = Once::new();
static SKIPPED: Once = Once::new();

/// Remembers the setting for the threads started later. The first call wins.
pub(crate) fn configure(setting: Setting) {
    let _ = SETTING.set(setting);
}

/// Whether bit 23 (`CAP_SYS_NICE`) is in the effective capabilities.
fn has_sys_nice() -> bool {
    const CAP_SYS_NICE: u32 = 23;
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let line = status.lines().find_map(|l| l.strip_prefix("CapEff:"))?;
            u64::from_str_radix(line.trim(), 16).ok()
        })
        .is_some_and(|effective| effective >> CAP_SYS_NICE & 1 == 1)
}

/// Raises the calling thread, named `role` in the log, as the setting says. Never fails the stream:
/// a refusal is logged (the first one as a warning) and the thread keeps its priority.
pub(crate) fn raise_current(role: &str) {
    let nice = match SETTING.get().copied().unwrap_or_default() {
        Setting::Off => return,
        Setting::Fixed(nice) => nice,
        Setting::Auto if has_sys_nice() => Nice::DEFAULT,
        Setting::Auto => {
            SKIPPED.call_once(|| {
                tracing::info!(
                    "thread priority left at normal: no CAP_SYS_NICE (see --thread-priority)"
                );
            });
            return;
        }
    };
    // SAFETY: `gettid` only reads the calling thread's id.
    let Ok(tid) = u32::try_from(unsafe { libc::gettid() }) else {
        return;
    };
    // SAFETY: `setpriority` takes plain integers; it changes only the thread `tid`, our own.
    let result =
        unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, libc::c_int::from(nice.get())) };
    if result == 0 {
        tracing::info!("the {role} thread (tid {tid}) runs at nice {nice}");
    } else {
        let error = std::io::Error::last_os_error();
        FAILED.call_once(|| {
            tracing::warn!(
                "could not set nice {nice} on the {role} thread: {error}; streaming threads keep normal priority"
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// A number is accepted exactly when Linux accepts it as a nice value, and kept as is.
        #[test]
        fn setting_accepts_only_valid_nice(value in any::<i8>()) {
            let parsed = value.to_string().parse::<Setting>();
            if (-20..=19).contains(&value) {
                prop_assert_eq!(parsed.map(|s| s == Setting::Fixed(Nice(value))), Ok(true));
            } else {
                prop_assert!(parsed.is_err());
            }
        }
    }
}
