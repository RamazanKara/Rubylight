//! A private game worker keeps this registration across capture restarts.
//! A controller that comes or goes invalidates the original inventory even if
//! Windows restores the same device list before the worker polls again. Mice,
//! keyboards and other HID devices may come and go, as the inventory never
//! listed them. So may a pad of ours that the driver keeps to another session:
//! no program here can open it.

use super::{Exposure, Snapshot, kind::may_be_controller, sample_with_pads, stable};
use crate::{
    input::{XUSB, own_pad, pad_owner},
    workstation::refusal::Number,
};
use anyhow::anyhow;
use butterpollo_session::workstation::game::controllers::Owner;
use butterpollo_session::workstation::supervisor::RefusalStep;
use std::{
    collections::BTreeSet,
    ffi::c_void,
    mem::offset_of,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::Devices::{
    DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA,
        CM_NOTIFY_EVENT_DATA_0_0, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_0,
        CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
        CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
    },
    HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
};
use windows::core::GUID;

/// How long XInput may take to number a private pad that was just plugged in.
const NUMBERED_WITHIN: Duration = Duration::from_secs(3);

/// How often an inventory may stay unknown before it counts as a loss, and the pause between two
/// looks. The devices are listed first and asked one by one, so a mouse that is unplugged in
/// between leaves a look without an answer. It may be several devices, which go one by one.
const LOOKS: u32 = 4;
const NEXT_LOOK: Duration = Duration::from_millis(10);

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
        let told = Arc::default();
        let listener = Listener::register(&told, GUID_DEVINTERFACE_HID)?;
        let pads = Listener::register(&told, XUSB)?;
        let baseline = stable(&read, &read)?;
        let exposure = baseline.exposure();
        if exposure.blocks_launch() {
            return Err(exposure);
        }
        // Before the first look at what Windows told: one of them may leave again.
        listener.told.hide(baseline.unreadable());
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
        self.listener.told.change() == 0
    }

    /// Re-enumerate only at launch, selection and capture boundaries.
    pub fn recheck(&self) -> Result<(), Exposure> {
        verify(&self.listener.told, &self.baseline, || {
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

    /// Like `unchanged`, but the refusal says what came or went first.
    pub fn check(&self) -> anyhow::Result<()> {
        let change = self
            .0
            .as_ref()
            .map_or(0, |watch| watch.listener.told.change());
        if change == 0 {
            return Ok(());
        }
        let error = anyhow!("controllers changed");
        Err(match change & (CAME | GONE) {
            0 => error.context(RefusalStep::FeedControllers),
            action => error
                .context(Number(change as u32 as i32))
                .context(if action == CAME {
                    RefusalStep::FeedDeviceCame
                } else {
                    RefusalStep::FeedDeviceGone
                }),
        })
    }

    /// See [`ControllerWatch::recheck`].
    pub fn recheck(&self) -> Result<(), Exposure> {
        self.0.as_ref().map_or(Ok(()), ControllerWatch::recheck)
    }
}

fn verify(
    told: &Told,
    baseline: &Snapshot,
    read: impl Fn() -> Result<Snapshot, Exposure>,
) -> Result<(), Exposure> {
    if told.change() != 0 {
        return Err(Exposure::Changed);
    }
    let mut looks = 1;
    let refusal = loop {
        match read() {
            Ok(now) if &now == baseline && told.change() == 0 => return Ok(()),
            Ok(_) => break Exposure::Changed,
            Err(Exposure::Unknown) if looks < LOOKS && told.change() == 0 => {
                looks += 1;
                std::thread::sleep(NEXT_LOOK);
            }
            Err(reason) => break reason,
        }
    };
    told.note(INVENTORY);
    Err(refusal)
}

/// The first change is kept: zero for none, else what it was over the vendor
/// and product (or the class) of the device.
const CAME: u64 = 1 << 32;
const GONE: u64 = 1 << 33;
/// No notification, but another inventory.
const INVENTORY: u64 = 1 << 34;

/// A device that came or went, by its terminated name.
struct Named {
    change: u64,
    name: Vec<u16>,
    /// One of our own XInput pads, not a HID device.
    pad: bool,
}

/// What Windows told one watch.
struct Told {
    changed: AtomicU64,
    /// HID devices and pads of ours that came or went since the last look.
    /// What they are can't be asked in the callback.
    named: Mutex<Vec<Named>>,
    /// Our pads that the driver keeps to another session, by [`key`]. They are
    /// asked when they come, as nobody can ask one that is gone.
    hidden: Mutex<BTreeSet<Vec<u16>>>,
    may_be_controller: fn(&[u16]) -> bool,
    pad_owner: fn(&[u16]) -> Option<Owner>,
}

impl Default for Told {
    fn default() -> Self {
        Self {
            changed: AtomicU64::default(),
            named: Mutex::default(),
            hidden: Mutex::default(),
            may_be_controller,
            pad_owner,
        }
    }
}

/// Windows doesn't promise the case of a device's name.
fn key(name: &[u16]) -> Vec<u16> {
    let lower = |unit: &u16| match u8::try_from(*unit) {
        Ok(ascii) => u16::from(ascii.to_ascii_lowercase()),
        Err(_) => *unit,
    };
    name.iter().map(lower).collect()
}

impl Told {
    /// The first change of a controller, zero for none.
    fn change(&self) -> u64 {
        let named = std::mem::take(&mut *self.named.lock().unwrap_or_else(PoisonError::into_inner));
        for (at, Named { change, name, pad }) in named.iter().enumerate() {
            let controller = if *pad {
                // The driver answers for the pad that has the name now. One that came and
                // has gone again since is past asking, whoever read it.
                let replaced = change & GONE == 0
                    && (named[at + 1..].iter())
                        .any(|later| later.pad && key(&later.name) == key(name));
                replaced || self.pad_concerns(*change, name)
            } else {
                (self.may_be_controller)(name)
            };
            if controller {
                self.note(*change);
            }
        }
        self.changed.load(Ordering::Acquire)
    }

    /// Our pads that no program of this session can open.
    fn hide<'a>(&self, names: impl Iterator<Item = &'a [u16]>) {
        let mut hidden = self.hidden.lock().unwrap_or_else(PoisonError::into_inner);
        hidden.extend(names.map(key));
    }

    /// Whether a pad of ours that came or went is one this session reads, or
    /// may have read. Only a pad that the driver refused us when it came, and
    /// that pad when it goes, is none: an answer that is missing counts.
    fn pad_concerns(&self, change: u64, name: &[u16]) -> bool {
        let mut hidden = self.hidden.lock().unwrap_or_else(PoisonError::into_inner);
        if change & GONE != 0 {
            return !hidden.remove(&key(name));
        }
        // The same name again is another pad, with readers of its own.
        hidden.remove(&key(name));
        match (self.pad_owner)(name) {
            Some(Owner::Hidden) => {
                hidden.insert(key(name));
                false
            }
            _ => true,
        }
    }

    fn note(&self, change: u64) {
        // Only the first one is the cause. It stays for good either way.
        let _ = self
            .changed
            .compare_exchange(0, change, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Vendor and product in a device interface's name, such as `VID_045E&PID_028E`
/// or Bluetooth's `VID&0002045e_PID&02e0`. Nothing else is read from it.
fn model(name: impl Iterator<Item = u16>) -> Option<u32> {
    let name: String = char::decode_utf16(name.take_while(|c| *c != 0))
        .map(|c| c.map_or('?', |c| c.to_ascii_uppercase()))
        .collect();
    let number = |key: &str| {
        let rest = &name[name.find(key)? + key.len()..];
        let digits = rest
            .find(|c: char| !c.is_ascii_hexdigit())
            .map_or(rest, |end| &rest[..end]);
        u32::from_str_radix(digits.get(digits.len().checked_sub(4)?..)?, 16).ok()
    };
    let vendor = number("VID_").or_else(|| number("VID&"))?;
    let product = number("PID_").or_else(|| number("PID&"))?;
    Some(vendor << 16 | product)
}

struct Listener {
    handle: HCMNOTIFICATION,
    told: Arc<Told>,
}

impl Listener {
    /// Notes in `told` that a device of `class` came or went.
    fn register(told: &Arc<Told>, class: GUID) -> Result<Self, Exposure> {
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface = CM_NOTIFY_FILTER_0_0 { ClassGuid: class };
        let told = told.clone();
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the sized filter and output handle are valid for the call.
        // The context has a stable address until unregister drains callbacks.
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                Some(Arc::as_ptr(&told).cast()),
                Some(notify),
                &mut handle,
            )
        };
        if result != CR_SUCCESS {
            return Err(Exposure::Unknown);
        }
        if handle.is_invalid() {
            // Registration succeeded but we cannot prove teardown is safe.
            std::mem::forget(told);
            return Err(Exposure::Unknown);
        }
        Ok(Self { handle, told })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: only this owner unregisters, outside the callback. Windows
        // waits for in-flight callbacks before successful return. On failure
        // preserve just the callback context for the rest of the worker.
        if unsafe { CM_Unregister_Notification(self.handle) } != CR_SUCCESS {
            std::mem::forget(self.told.clone());
        }
    }
}

unsafe extern "system" fn notify(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    data: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    // Do not query devices, wait, or unregister in a PnP callback.
    // SAFETY: Listener supplies a live context.
    let told = unsafe { &*context.cast::<Told>() };
    let what = if action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL {
        GONE
    } else {
        CAME
    };
    let offset =
        offset_of!(CM_NOTIFY_EVENT_DATA, u) + offset_of!(CM_NOTIFY_EVENT_DATA_0_0, SymbolicLink);
    if data.is_null() || size as usize <= offset {
        told.note(what | 1);
        return 0;
    }
    // SAFETY: Windows passes `size` readable bytes of a device interface's
    // event, the only filter registered. Its name fills the rest of them.
    let (class, name) = unsafe {
        (
            (&raw const (*data).u.DeviceInterface.ClassGuid).read_unaligned(),
            std::slice::from_raw_parts(
                data.byte_add(offset).cast::<u16>(),
                (size as usize - offset) / size_of::<u16>(),
            ),
        )
    };
    let unnamed = if class == XUSB { 2 } else { 1 };
    let change = what | u64::from(model(name.iter().copied()).unwrap_or(unnamed));
    let name = name.iter().copied().take_while(|unit| *unit != 0);
    let name: Vec<u16> = name.chain(Some(0)).collect();
    let pad = class == XUSB;
    // Anybody else's XInput device is a controller for every session. One of
    // ours may be another session's, which the next look asks the driver.
    if pad && !own_pad(&name) {
        told.note(change);
        return 0;
    }
    // The other side holds this only to take the list.
    told.named
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Named { change, name, pad });
    0
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample_device;
    use super::*;
    use windows::Win32::Devices::DeviceAndDriverInstallation::CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL;

    fn signal(told: &Told, action: CM_NOTIFY_ACTION) {
        // SAFETY: the live context outlasts this synchronous callback. The
        // callback accepts a missing event body and ignores the handle.
        let result = unsafe {
            notify(
                HCMNOTIFICATION::default(),
                std::ptr::from_ref(told).cast(),
                action,
                std::ptr::null(),
                0,
            )
        };
        assert_eq!(result, 0);
    }

    /// The event Windows sends for the interface `name`.
    fn event(told: &Told, action: CM_NOTIFY_ACTION, class: GUID, name: &str) {
        let offset = offset_of!(CM_NOTIFY_EVENT_DATA, u)
            + offset_of!(CM_NOTIFY_EVENT_DATA_0_0, SymbolicLink);
        let name = crate::text::to_wide(name);
        let size = offset + size_of_val(name.as_slice());
        let mut body = vec![0u64; size.div_ceil(8)];
        let data: *mut CM_NOTIFY_EVENT_DATA = body.as_mut_ptr().cast();
        // SAFETY: the aligned body has room for the class and, after `offset`,
        // for the whole name, and it outlasts the synchronous callback.
        let result = unsafe {
            (&raw mut (*data).u.DeviceInterface.ClassGuid).write_unaligned(class);
            std::ptr::copy_nonoverlapping(name.as_ptr(), data.byte_add(offset).cast(), name.len());
            notify(
                HCMNOTIFICATION::default(),
                std::ptr::from_ref(told).cast(),
                action,
                data,
                size as u32,
            )
        };
        assert_eq!(result, 0);
    }

    #[test]
    fn only_a_controller_that_comes_or_goes_ends_the_watch() {
        const COMES: CM_NOTIFY_ACTION = CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL;
        const GOES: CM_NOTIFY_ACTION = CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL;
        const MOUSE: &str = r"\\?\HID#VID_046D&PID_C547&MI_00#7&1";
        const PAD: &str = r"\\?\HID#VID_054C&PID_0CE6&MI_03#7&2";
        let told = || Told {
            may_be_controller: |name| crate::text::from_wide(name).contains("0CE6"),
            ..Default::default()
        };
        let same = || Ok(sample_device());
        for (action, what) in [(COMES, CAME), (GOES, GONE)] {
            let told = told();
            for _ in 0..3 {
                event(&told, COMES, GUID_DEVINTERFACE_HID, MOUSE);
                event(&told, GOES, GUID_DEVINTERFACE_HID, MOUSE);
            }
            assert_eq!(told.change(), 0);
            assert_eq!(verify(&told, &sample_device(), same), Ok(()));
            // One that comes while the inventory is read counts as well.
            let read = || {
                event(&told, action, GUID_DEVINTERFACE_HID, PAD);
                same()
            };
            assert_eq!(
                verify(&told, &sample_device(), read),
                Err(Exposure::Changed)
            );
            event(&told, COMES, GUID_DEVINTERFACE_HID, MOUSE);
            assert_eq!(told.change(), what | 0x054c_0ce6);
        }
        // An XInput device is a controller whatever its name says.
        let told = told();
        event(&told, COMES, XUSB, r"\\?\USB#VID_046D&PID_C547#1");
        assert_eq!(told.change(), CAME | 0x046d_c547);
    }

    #[test]
    fn a_pad_of_ours_for_another_session_comes_and_goes_unnoticed() {
        const COMES: CM_NOTIFY_ACTION = CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL;
        const GOES: CM_NOTIFY_ACTION = CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL;
        const THEIRS: &str = r"\\?\SWD#RubylightXInput#Pad1#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}";
        const READABLE: &str =
            r"\\?\SWD#RubylightXInput#Pad2#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}";
        // The driver refuses this session the first pad and lets it read the second.
        let told = || Told {
            pad_owner: |name| {
                let name = crate::text::from_wide(name).to_ascii_lowercase();
                Some(if name.contains("pad1") {
                    Owner::Hidden
                } else {
                    Owner::Foreign
                })
            },
            ..Default::default()
        };
        let quiet = told();
        for _ in 0..3 {
            event(&quiet, COMES, XUSB, THEIRS);
            assert_eq!(quiet.change(), 0);
            // Windows may spell the name another way when the pad goes.
            event(&quiet, GOES, XUSB, &THEIRS.to_ascii_uppercase());
            assert_eq!(quiet.change(), 0);
        }
        // One that was there before the watch began is known from its first look.
        let wide = crate::text::to_wide(THEIRS);
        quiet.hide([wide.as_slice()].into_iter());
        event(&quiet, GOES, XUSB, THEIRS);
        assert_eq!(quiet.change(), 0);
        assert_eq!(
            verify(&quiet, &sample_device(), || Ok(sample_device())),
            Ok(())
        );

        // A pad this session can read ends the watch, and so does one that goes
        // without the driver ever having refused it here.
        let read = told();
        event(&read, COMES, XUSB, READABLE);
        assert_eq!(read.change(), CAME | 2);
        let unknown = told();
        event(&unknown, GOES, XUSB, THEIRS);
        assert_eq!(unknown.change(), GONE | 2);
        // Between two looks a pad came, went and another took its name. The driver can only
        // answer for the last one, so the first counts as one this session read.
        let replaced = told();
        event(&replaced, COMES, XUSB, THEIRS);
        event(&replaced, GOES, XUSB, THEIRS);
        event(&replaced, COMES, XUSB, THEIRS);
        assert_eq!(replaced.change(), CAME | 2);
        // The name of a hidden pad that left says nothing about the next one.
        let reused = Told {
            pad_owner: |_| None,
            ..Default::default()
        };
        reused.hide([wide.as_slice()].into_iter());
        event(&reused, COMES, XUSB, THEIRS);
        assert_eq!(reused.change(), CAME | 2);
    }

    #[test]
    fn a_transient_interface_change_during_or_between_samples_is_permanent() {
        for during in [false, true] {
            let told = Told::default();
            let baseline = sample_device();
            assert_eq!(verify(&told, &baseline, || Ok(sample_device())), Ok(()));
            let interrupt = || {
                signal(&told, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
                signal(&told, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
            };
            if !during {
                interrupt();
            }
            assert_eq!(
                verify(&told, &baseline, || {
                    assert!(during);
                    interrupt();
                    Ok(sample_device())
                }),
                Err(Exposure::Changed)
            );
            assert_eq!(
                verify(&told, &baseline, || panic!()),
                Err(Exposure::Changed)
            );
        }
    }

    #[test]
    fn replacement_or_missing_inventory_retires_the_original_watch() {
        let replacement = || {
            let mut other = sample_device();
            other.collections.values_mut().next().unwrap().handle += 1;
            other
        };
        // Equal safety classifications cannot identify the original device.
        assert_eq!(replacement().exposure(), sample_device().exposure());
        for reason in [Exposure::Changed, Exposure::Unknown] {
            let told = Told::default();
            let baseline = sample_device();
            let read = || match reason {
                Exposure::Changed => Ok(replacement()),
                unknown => Err(unknown),
            };
            assert_eq!(verify(&told, &baseline, read), Err(reason));
            assert_eq!(
                verify(&told, &baseline, || panic!()),
                Err(Exposure::Changed)
            );
        }
    }

    #[test]
    fn a_mouse_unplugged_during_a_look_only_makes_it_look_again() {
        let looks = std::cell::Cell::new(0);
        // Gives no answer until the look `answers`.
        let read = |answers: u32| {
            looks.set(looks.get() + 1);
            if looks.get() < answers {
                Err(Exposure::Unknown)
            } else {
                Ok(sample_device())
            }
        };
        let told = Told::default();
        assert_eq!(verify(&told, &sample_device(), || read(LOOKS)), Ok(()));
        assert_eq!((looks.take(), told.change()), (LOOKS, 0));
        assert_eq!(verify(&told, &sample_device(), || read(1)), Ok(()));
        assert_eq!(looks.take(), 1);

        // A look that stays unknown ends the watch, and so does a controller meanwhile.
        assert_eq!(
            verify(&told, &sample_device(), || read(LOOKS + 1)),
            Err(Exposure::Unknown)
        );
        assert_eq!((looks.take(), told.change()), (LOOKS, INVENTORY));
        let told = Told::default();
        let came = || {
            signal(&told, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
            read(2)
        };
        assert_eq!(
            verify(&told, &sample_device(), came),
            Err(Exposure::Unknown)
        );
        assert_eq!(looks.get(), 1);
        assert_ne!(told.change(), 0);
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
        let told = &game.0.as_ref().unwrap().listener.told;
        signal(told, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
        assert!(!game.unchanged());
        assert_eq!(game.recheck(), Err(Exposure::Changed));
        // A later removal does not hide what came first.
        signal(told, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
        let error = game.check().unwrap_err();
        assert_eq!(
            error.downcast_ref::<RefusalStep>(),
            Some(&RefusalStep::FeedDeviceCame)
        );
        assert_eq!(crate::workstation::refusal::status(&error), Some(1));
        assert!(work.check().is_ok());
    }

    #[test]
    fn only_vendor_and_product_are_read_from_a_devices_name() {
        for (name, expected) in [
            (
                r"\\?\HID#VID_045E&PID_028E&IG_00#7&1a2b3c",
                Some(0x045e_028e),
            ),
            (
                r"\\?\HID#{00001812-0000}_Dev_VID&02045e_PID&0b13_REV&0509#8&1",
                Some(0x045e_0b13),
            ),
            (r"\\?\ROOT#SYSTEM#0001#{ec87f1e3}", None),
            (r"\\?\HID#VID_&PID_", None),
        ] {
            assert_eq!(model(name.encode_utf16()), expected, "{name}");
        }
    }

    #[test]
    fn windows_registration_owns_and_releases_only_its_callback_context() {
        for class in [GUID_DEVINTERFACE_HID, XUSB] {
            let listener = Listener::register(&Arc::default(), class).unwrap();
            let told = Arc::downgrade(&listener.told);
            signal(&listener.told, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
            assert_ne!(listener.told.change(), 0);
            drop(listener);
            assert!(told.upgrade().is_none());
        }
    }
}
