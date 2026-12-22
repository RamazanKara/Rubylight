//! A private game worker keeps this registration across capture restarts.
//! A HID arrival or removal invalidates the original inventory even if
//! Windows restores the same device list before the worker polls again.

use super::{Exposure, Snapshot, sample_with_pads, stable};
use crate::input::XUSB;
#[cfg(any(test, feature = "test-devices"))]
use butterpollo_session::workstation::game::controllers::Owner;
use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::Devices::{
    DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_0,
        CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
        CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
    },
    HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
};
use windows::core::GUID;

/// How long XInput may take to number a private pad that was just plugged in.
const NUMBERED_WITHIN: Duration = Duration::from_secs(3);

/// Negative evidence only. A quiet watch cannot establish a private input
/// route, cover every XInput implementation or authorize controller input.
pub struct ControllerWatch {
    listener: Listener,
    /// An XInput device brings no HID notification of its own.
    _pads: Listener,
    baseline: Snapshot,
    read: Read,
}

type Read = Box<dyn Fn() -> Option<Snapshot>>;

impl ControllerWatch {
    /// For the session of a game with a private pad. It has to be the only
    /// controller there. XInput may still be numbering it.
    pub fn with_private_pad() -> Result<Self, Exposure> {
        Self::reading(NUMBERED_WITHIN, || Box::new(sample_with_pads))
    }

    fn reading(numbered_within: Duration, read: impl Fn() -> Read) -> Result<Self, Exposure> {
        let until = Instant::now() + numbered_within;
        loop {
            match Self::begin(read()) {
                Err(Exposure::Changed | Exposure::Unknown) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                ended => return ended,
            }
        }
    }

    fn begin(read: Read) -> Result<Self, Exposure> {
        let changed = Arc::default();
        let listener = Listener::register(&changed, GUID_DEVINTERFACE_HID)?;
        let pads = Listener::register(&changed, XUSB)?;
        let baseline = stable(&read, &read)?;
        let exposure = baseline.exposure();
        if exposure.blocks_launch() {
            return Err(exposure);
        }
        let watch = Self {
            listener,
            _pads: pads,
            baseline,
            read,
        };
        if !watch.unchanged() {
            return Err(Exposure::Changed);
        }
        Ok(watch)
    }

    /// Cheap enough to check on either side of every packet and picture.
    pub fn unchanged(&self) -> bool {
        !self.listener.changed.load(Ordering::Acquire)
    }

    /// Re-enumerate only at launch, selection and capture boundaries.
    pub fn recheck(&self) -> Result<(), Exposure> {
        verify(&self.listener.changed, &self.baseline, || {
            stable(&self.read, &self.read)
        })
    }
}

/// What one private worker has to know about the controllers at the PC.
/// A game reads controllers, so it may see none but its own. Work is given
/// no controller and forwards none: one at the PC, or in a game streamed from
/// the PC's own session beside it, must neither keep Work closed nor end it.
pub struct WorkerDevices(Option<ControllerWatch>);

impl WorkerDevices {
    pub fn acquire(game: bool) -> Result<Self, Exposure> {
        Self::watched(game, ControllerWatch::with_private_pad)
    }

    fn watched(
        game: bool,
        watch: impl FnOnce() -> Result<ControllerWatch, Exposure>,
    ) -> Result<Self, Exposure> {
        Ok(Self(game.then(watch).transpose()?))
    }

    /// The worker of a game in `session`, whose XInput devices are what `pads` says now, each
    /// one a player there unless it is another session's. For the host's tests of a start.
    #[cfg(any(test, feature = "test-devices"))]
    pub fn with_pads(
        session: u32,
        pads: impl Fn() -> Vec<Owner> + Clone + 'static,
    ) -> Result<Self, Exposure> {
        let snapshot = move || {
            let pads = pads();
            let players = pads.iter().filter(|owner| **owner != Owner::Hidden).count();
            Some(Snapshot {
                session,
                slots: (1u8 << players) - 1,
                collections: Default::default(),
                pads: Some((0u16..).map(|n| vec![n]).zip(pads).collect()),
            })
        };
        Self::watched(true, || {
            ControllerWatch::reading(Duration::ZERO, || Box::new(snapshot.clone()))
        })
    }

    /// See [`ControllerWatch::unchanged`].
    pub fn unchanged(&self) -> bool {
        self.0.as_ref().is_none_or(ControllerWatch::unchanged)
    }

    /// See [`ControllerWatch::recheck`].
    pub fn recheck(&self) -> Result<(), Exposure> {
        self.0.as_ref().map_or(Ok(()), ControllerWatch::recheck)
    }
}

fn verify(
    changed: &AtomicBool,
    baseline: &Snapshot,
    read: impl FnOnce() -> Result<Snapshot, Exposure>,
) -> Result<(), Exposure> {
    if changed.load(Ordering::Acquire) {
        return Err(Exposure::Changed);
    }
    let refusal = match read() {
        Ok(now) if &now == baseline && !changed.load(Ordering::Acquire) => return Ok(()),
        Ok(_) => Exposure::Changed,
        Err(reason) => reason,
    };
    changed.store(true, Ordering::Release);
    Err(refusal)
}

struct Listener {
    handle: HCMNOTIFICATION,
    changed: Arc<AtomicBool>,
}

impl Listener {
    /// Notes in `changed` that a device of `class` came or went.
    fn register(changed: &Arc<AtomicBool>, class: GUID) -> Result<Self, Exposure> {
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface = CM_NOTIFY_FILTER_0_0 { ClassGuid: class };
        let changed = changed.clone();
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the sized filter and output handle are valid for the call.
        // The atomic has a stable address until unregister drains callbacks.
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                Some(Arc::as_ptr(&changed).cast()),
                Some(notify),
                &mut handle,
            )
        };
        if result != CR_SUCCESS {
            return Err(Exposure::Unknown);
        }
        if handle.is_invalid() {
            // Registration succeeded but we cannot prove teardown is safe.
            std::mem::forget(changed);
            return Err(Exposure::Unknown);
        }
        Ok(Self { handle, changed })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: only this owner unregisters, outside the callback. Windows
        // waits for in-flight callbacks before successful return. On failure
        // preserve just the callback context for the rest of the worker.
        if unsafe { CM_Unregister_Notification(self.handle) } != CR_SUCCESS {
            std::mem::forget(self.changed.clone());
        }
    }
}

unsafe extern "system" fn notify(
    _: HCMNOTIFICATION,
    context: *const c_void,
    _: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    // SAFETY: Listener supplies a live atomic. Do not query devices, inspect
    // the interface path, block, or unregister in a PnP callback.
    unsafe { &*context.cast::<AtomicBool>() }.store(true, Ordering::Release);
    0
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample_device;
    use super::*;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
    };

    fn signal(flag: &AtomicBool, action: CM_NOTIFY_ACTION) {
        // SAFETY: the live flag outlasts this synchronous callback. The
        // callback ignores the event body and registration handle.
        let result = unsafe {
            notify(
                HCMNOTIFICATION::default(),
                std::ptr::from_ref(flag).cast(),
                action,
                std::ptr::null(),
                0,
            )
        };
        assert_eq!(result, 0);
    }

    #[test]
    fn a_transient_interface_change_during_or_between_samples_is_permanent() {
        for during in [false, true] {
            let changed = AtomicBool::new(false);
            let baseline = sample_device();
            assert_eq!(verify(&changed, &baseline, || Ok(sample_device())), Ok(()));
            let interrupt = || {
                signal(&changed, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
                signal(&changed, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
            };
            if !during {
                interrupt();
            }
            assert_eq!(
                verify(&changed, &baseline, || {
                    assert!(during);
                    interrupt();
                    Ok(sample_device())
                }),
                Err(Exposure::Changed)
            );
            assert_eq!(
                verify(&changed, &baseline, || panic!()),
                Err(Exposure::Changed)
            );
        }
    }

    #[test]
    fn replacement_or_missing_inventory_retires_the_original_watch() {
        let mut replacement = sample_device();
        replacement.collections.values_mut().next().unwrap().handle += 1;
        // Equal safety classifications cannot identify the original device.
        assert_eq!(replacement.exposure(), sample_device().exposure());
        for (result, reason) in [
            (Ok(replacement), Exposure::Changed),
            (Err(Exposure::Unknown), Exposure::Unknown),
        ] {
            let changed = AtomicBool::new(false);
            let baseline = sample_device();
            assert_eq!(verify(&changed, &baseline, || result), Err(reason));
            assert_eq!(
                verify(&changed, &baseline, || panic!()),
                Err(Exposure::Changed)
            );
        }
    }

    #[test]
    fn controllers_at_the_pc_concern_a_game_and_never_work() {
        let present = || Err(Exposure::UnmappedXinput);
        let work = WorkerDevices::watched(false, present).ok().unwrap();
        assert!(work.unchanged());
        assert_eq!(work.recheck(), Ok(()));
        assert_eq!(
            WorkerDevices::watched(true, present).err(),
            Some(Exposure::UnmappedXinput)
        );

        let game = WorkerDevices::watched(true, || {
            Ok(ControllerWatch {
                listener: Listener::register(&Arc::default(), GUID_DEVINTERFACE_HID)?,
                _pads: Listener::register(&Arc::default(), XUSB)?,
                baseline: sample_device(),
                read: Box::new(|| Some(sample_device())),
            })
        })
        .ok()
        .unwrap();
        let changed = &game.0.as_ref().unwrap().listener.changed;
        signal(changed, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
        assert!(!game.unchanged());
        assert_eq!(game.recheck(), Err(Exposure::Changed));
    }

    #[test]
    fn windows_registration_owns_and_releases_only_its_callback_context() {
        for class in [GUID_DEVINTERFACE_HID, XUSB] {
            let listener = Listener::register(&Arc::default(), class).unwrap();
            let changed = Arc::downgrade(&listener.changed);
            signal(&listener.changed, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
            assert!(listener.changed.load(Ordering::Acquire));
            drop(listener);
            assert!(changed.upgrade().is_none());
        }
    }
}
