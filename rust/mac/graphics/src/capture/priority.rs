//! Scheduling for the synchronous stages of a live stream.

use libc::qos_class_t::{
    self as Class, QOS_CLASS_UNSPECIFIED, QOS_CLASS_USER_INTERACTIVE, QOS_CLASS_UTILITY,
};
use std::marker::PhantomData;

#[derive(Clone, Copy)]
struct Quality(Class, i32);

impl Quality {
    fn current() -> Option<Self> {
        let mut current = Self(QOS_CLASS_UNSPECIFIED, 0);
        // SAFETY: Both outputs are writable and the thread is the caller.
        let status = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut current.0, &mut current.1)
        };
        // An opted-out thread cannot be restored by setting UNSPECIFIED.
        if status != 0 || matches!(current.0, QOS_CLASS_UNSPECIFIED) {
            tracing::debug!(status, "no restorable thread QoS");
            return None;
        }
        Some(current)
    }

    fn apply(self) -> bool {
        // SAFETY: Only changes the calling thread, using a known class and
        // either zero or the offset returned by pthread_get_qos_class_np.
        let status = unsafe { libc::pthread_set_qos_class_self_np(self.0, self.1) };
        if status != 0 {
            tracing::debug!(status, class=?self.0, "macOS refused the thread QoS change");
        }
        status == 0
    }
}

/// Restores the caller's requested class and relative priority on that thread.
#[must_use]
pub struct Priority {
    previous: Option<Quality>,
    thread_bound: PhantomData<*mut ()>,
}

impl Drop for Priority {
    fn drop(&mut self) {
        if let Some(previous) = self.previous {
            previous.apply();
        }
    }
}

impl Default for Priority {
    fn default() -> Self {
        Self::new()
    }
}

fn enter_from(
    current: Option<Quality>,
    class: Class,
    apply: impl FnOnce(Quality) -> bool,
) -> Option<Quality> {
    match current {
        Some(old) if old.0 as u32 == class as u32 && old.1 == 0 => None,
        Some(old) => apply(Quality(class, 0)).then_some(old),
        None => {
            // An opted-out thread (`QOS_CLASS_UNSPECIFIED`) still needs the
            // elevated class applied, even though `Drop` cannot restore it.
            let _ = apply(Quality(class, 0));
            None
        }
    }
}

impl Priority {
    fn enter(class: Class) -> Self {
        let previous = enter_from(Quality::current(), class, Quality::apply);
        Self {
            previous,
            thread_bound: PhantomData,
        }
    }

    /// The client waits on every stage from input to the last packet.
    pub fn new() -> Self {
        Self::enter(QOS_CLASS_USER_INTERACTIVE)
    }

    pub fn input() -> Self {
        Self::new()
    }

    /// Only the PyroWave bandwidth probe uses this entry point on macOS.
    pub fn scoped() -> Self {
        Self {
            previous: None,
            thread_bound: PhantomData,
        }
    }

    pub(crate) fn encoder(probe: bool) -> Self {
        if probe {
            Self::enter(QOS_CLASS_UTILITY)
        } else {
            Self::new()
        }
    }
}

#[test]
fn nested_media_guards_restore_the_class_and_offset() {
    std::thread::spawn(|| {
        let current = || {
            let Quality(class, offset) = Quality::current().unwrap();
            (class as u32, offset)
        };
        assert!(Quality(QOS_CLASS_UTILITY, -2).apply());
        let before = current();
        assert_eq!(before, (QOS_CLASS_UTILITY as u32, -2));
        {
            let _probe = Priority::scoped();
            assert_eq!(current(), before);
            let _media = Priority::input();
            let live = (QOS_CLASS_USER_INTERACTIVE as u32, 0);
            assert_eq!(current(), live);
            {
                let _nested = Priority::new();
                assert_eq!(current(), live);
                let _encoder_probe = Priority::encoder(true);
                assert_eq!(current(), (QOS_CLASS_UTILITY as u32, 0));
            }
            assert_eq!(current(), live);
        }
        assert_eq!(current(), before);
    })
    .join()
    .unwrap();
}

#[test]
fn unspecified_prior_qos_still_applies_requested_class() {
    let mut applied = None;
    let previous = enter_from(None, QOS_CLASS_USER_INTERACTIVE, |target| {
        applied = Some((target.0 as u32, target.1));
        true
    });
    assert_eq!(applied, Some((QOS_CLASS_USER_INTERACTIVE as u32, 0)));
    assert!(previous.is_none());
}
