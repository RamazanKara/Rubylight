//! Read-only game controller checks for the calling Windows session.
//! No input registration, reports, buttons or vibration, and no device is
//! opened but Rubylight's own pads, to ask whose they are. Only a background
//! game's worker reads its one private pad once, to prove that the pad
//! arrives there ([`only_pad`]).
//! Raw handles and device paths stay private to the observing worker.

mod kind;
mod watch;
pub use watch::{ControllerWatch, WorkerDevices};

use crate::{
    input::{XUSB, device_interfaces, pad_owner},
    process::current_session,
};
use std::collections::BTreeMap;
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CR_NO_SUCH_VALUE, CR_SUCCESS, HDEVINFO,
                SP_DEVICE_INTERFACE_DATA, SP_DEVINFO_DATA, SetupDiCreateDeviceInfoList,
                SetupDiDestroyDeviceInfoList, SetupDiGetDeviceInterfaceDetailW,
                SetupDiOpenDeviceInterfaceW,
            },
            Properties::{DEVPKEY_Device_SessionId, DEVPROP_TYPE_EMPTY, DEVPROP_TYPE_UINT32},
        },
        Foundation::{
            ERROR_DEVICE_NOT_CONNECTED, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE,
        },
        UI::Input::{
            GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RID_DEVICE_INFO,
            RIDI_DEVICEINFO, RIDI_DEVICENAME, RIM_TYPEHID, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
            XboxController::{
                XINPUT_CAPABILITIES, XINPUT_FLAG, XINPUT_STATE, XInputGetCapabilities,
                XInputGetState, XUSER_MAX_COUNT,
            },
        },
    },
    core::{HRESULT, PCWSTR},
};

pub use butterpollo_session::workstation::game::controllers::Exposure;
use butterpollo_session::workstation::game::{controllers::Owner, pad::State};

#[derive(PartialEq, Eq)]
struct Collection {
    handle: usize,
    usage: u16,
    owner: Option<u32>,
}

struct Snapshot {
    session: u32,
    slots: u8,
    collections: BTreeMap<Vec<u16>, Collection>,
    /// Whose each XInput device is, for a session that has a private pad.
    pads: Option<BTreeMap<Vec<u16>, Owner>>,
}

/// Two looks are the same when this session reads the same controllers. A pad of ours that the
/// driver keeps to another session ([`Owner::Hidden`]) is none of them: the controller of a
/// stream at the PC comes and goes there without a trace here.
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
            && self.slots == other.slots
            && self.collections == other.collections
            && self.pads.is_some() == other.pads.is_some()
            && self.readable().eq(other.readable())
    }
}
impl Eq for Snapshot {}

pub fn observe() -> Exposure {
    stable(sample, sample).map_or_else(|refusal| refusal, |s| s.exposure())
}

/// What XInput reads in this session from its only controller. `None` with
/// any other number of them. Only a background game's worker asks, and no
/// user has touched that pad yet when it does.
pub(super) fn only_pad() -> Option<State> {
    let mut found = None;
    for index in 0..XUSER_MAX_COUNT {
        let mut state = XINPUT_STATE::default();
        // SAFETY: index is a supported slot and state outlives the call.
        match unsafe { XInputGetState(index, &mut state) } {
            n if n == ERROR_SUCCESS.0 => {
                if found.replace(state.Gamepad).is_some() {
                    return None;
                }
            }
            n if n == ERROR_DEVICE_NOT_CONNECTED.0 => {}
            _ => return None,
        }
    }
    found.map(|pad| State {
        buttons: pad.wButtons.0,
        triggers: [pad.bLeftTrigger, pad.bRightTrigger],
        sticks: [pad.sThumbLX, pad.sThumbLY, pad.sThumbRX, pad.sThumbRY],
    })
}

fn stable(
    first: impl FnOnce() -> Option<Snapshot>,
    second: impl FnOnce() -> Option<Snapshot>,
) -> Result<Snapshot, Exposure> {
    let initial = first().ok_or(Exposure::Unknown)?;
    let next = second().ok_or(Exposure::Unknown)?;
    if initial != next {
        return Err(Exposure::Changed);
    }
    Ok(initial)
}

impl Snapshot {
    /// The XInput devices this session can open, each with its owner.
    fn readable(&self) -> impl Iterator<Item = (&Vec<u16>, &Owner)> {
        let pads = self.pads.iter().flatten();
        pads.filter(|(_, owner)| **owner != Owner::Hidden)
    }

    /// The names of our pads that the driver keeps to another session.
    fn unreadable(&self) -> impl Iterator<Item = &[u16]> {
        let pads = self.pads.iter().flatten();
        pads.filter(|(_, owner)| **owner == Owner::Hidden)
            .map(|(name, _)| name.as_slice())
    }

    fn exposure(&self) -> Exposure {
        let collections = self.collections.values().map(|device| device.owner);
        match &self.pads {
            None => Exposure::classify(self.session, collections, self.slots != 0),
            Some(pads) => Exposure::with_private_pad(
                self.session,
                collections,
                pads.values().copied(),
                self.slots.count_ones() as usize,
            ),
        }
    }
}

/// [`sample`] for the session of a game that has a pad of its own.
fn sample_with_pads() -> Option<Snapshot> {
    let pads = device_interfaces(&XUSB, None)?
        .into_iter()
        .map(|path| pad_owner(&path).map(|owner| (path, owner)))
        .collect::<Option<_>>()?;
    Some(Snapshot {
        pads: Some(pads),
        ..sample()?
    })
}

fn sample() -> Option<Snapshot> {
    let session = current_session()
        .ok()
        .filter(|id| !matches!(*id, 0 | u32::MAX))?;
    let mut slots = 0u8;
    for index in 0..XUSER_MAX_COUNT {
        let mut caps = XINPUT_CAPABILITIES::default();
        // SAFETY: index is a supported slot. Flags zero asks for all types.
        // This call reads capabilities only, never current gamepad state.
        match unsafe { XInputGetCapabilities(index, XINPUT_FLAG(0), &mut caps) } {
            n if n == ERROR_SUCCESS.0 => slots |= 1 << index,
            n if n == ERROR_DEVICE_NOT_CONNECTED.0 => {}
            _ => return None,
        }
    }

    // Reject oversized or changing lists. Never retry into a bigger allocation.
    let mut devices = [RAWINPUTDEVICELIST::default(); 256];
    let mut capacity = devices.len() as u32;
    // SAFETY: aligned, initialized array with capacity in elements and the
    // element size in bytes. UINT_MAX on error fails the slice bound.
    let count = unsafe {
        GetRawInputDeviceList(
            Some(devices.as_mut_ptr()),
            &mut capacity,
            size_of::<RAWINPUTDEVICELIST>() as u32,
        )
    };
    let mut collections = BTreeMap::new();
    for device in devices.get(..count as usize)? {
        match device.dwType {
            RIM_TYPEMOUSE | RIM_TYPEKEYBOARD => continue,
            RIM_TYPEHID if !device.hDevice.is_invalid() => {}
            _ => return None,
        }
        let mut bytes = size_of::<RID_DEVICE_INFO>() as u32;
        let mut info = RID_DEVICE_INFO {
            cbSize: bytes,
            ..Default::default()
        };
        // SAFETY: the initialized structure and byte count agree.
        let result = unsafe {
            GetRawInputDeviceInfoW(
                Some(device.hDevice),
                RIDI_DEVICEINFO,
                Some((&raw mut info).cast()),
                &mut bytes,
            )
        };
        if result != size_of::<RID_DEVICE_INFO>() as u32 || info.dwType != RIM_TYPEHID {
            return None;
        }
        // SAFETY: both the list entry and the returned type select HID.
        let hid = unsafe { info.Anonymous.hid };
        if !kind::is_controller(hid.usUsagePage, hid.usUsage) {
            continue;
        }
        let path = path(device.hDevice)?;
        let device = Collection {
            handle: device.hDevice.0 as usize,
            usage: hid.usUsage,
            owner: owner(&path)?,
        };
        if collections.insert(path, device).is_some() {
            return None;
        }
    }
    Some(Snapshot {
        session,
        slots,
        collections,
        pads: None,
    })
}

fn path(device: HANDLE) -> Option<Vec<u16>> {
    let mut path = vec![u16::MAX; 1024];
    let mut chars = path.len() as u32;
    // SAFETY: RIDI_DEVICENAME expects capacity in UTF-16 code units.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            Some(device),
            RIDI_DEVICENAME,
            Some(path.as_mut_ptr().cast()),
            &mut chars,
        )
    };
    let end = path.iter().position(|c| *c == 0)?;
    if end == 0 || !(end..=end + 1).contains(&(read as usize)) {
        return None;
    }
    path.truncate(end + 1);
    Some(path)
}

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the one successful list creation.
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// Outer None is a query failure. Inner None is an explicitly absent
/// DEVPKEY_Device_SessionId, which Windows treats as unrestricted.
fn owner(path: &[u16]) -> Option<Option<u32>> {
    if path.last() != Some(&0) {
        return None;
    }
    let mut interface = SP_DEVICE_INTERFACE_DATA {
        cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
        ..Default::default()
    };
    let mut device = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    let mut size = 0;
    // SAFETY: the path is terminated by path(), and the sized structures
    // and information set live through all three SetupAPI calls. Asking
    // for just the device data returns ERROR_INSUFFICIENT_BUFFER by design.
    let (set, error) = unsafe {
        let set = Devices(SetupDiCreateDeviceInfoList(None, None).ok()?);
        SetupDiOpenDeviceInterfaceW(set.0, PCWSTR(path.as_ptr()), 0, Some(&mut interface)).ok()?;
        let error = SetupDiGetDeviceInterfaceDetailW(
            set.0,
            &interface,
            None,
            0,
            Some(&mut size),
            Some(&mut device),
        )
        .err()?;
        (set, error)
    };
    if size == 0
        || device.DevInst == 0
        || error.code() != HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0)
    {
        return None;
    }
    let mut ty = DEVPROP_TYPE_EMPTY;
    let mut session = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: DevInst belongs to the live set. The property must fill
    // exactly one u32, and its reported type is verified before use.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            device.DevInst,
            &DEVPKEY_Device_SessionId,
            &mut ty,
            Some((&raw mut session).cast()),
            &mut bytes,
            0,
        )
    };
    drop(set);
    match status {
        CR_SUCCESS if ty == DEVPROP_TYPE_UINT32 && bytes == 4 => Some(Some(session)),
        CR_NO_SUCH_VALUE => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sample_device() -> Snapshot {
        Snapshot {
            session: 2,
            slots: 0,
            collections: BTreeMap::from([(
                vec![1, 0],
                Collection {
                    handle: 10,
                    usage: 5,
                    owner: Some(2),
                },
            )]),
            pads: None,
        }
    }

    /// The session of a game with its own pad, and one of the PC's it can't open.
    pub(super) fn sample_with_pad() -> Snapshot {
        Snapshot {
            session: 2,
            slots: 1,
            collections: BTreeMap::new(),
            pads: Some(BTreeMap::from([
                (vec![1, 0], Owner::Session(2)),
                (vec![2, 0], Owner::Hidden),
            ])),
        }
    }

    #[test]
    fn a_private_pad_is_told_from_every_other_one() {
        assert_eq!(sample_with_pad().exposure(), Exposure::SessionScoped);
        let without_asking = Snapshot {
            pads: None,
            ..sample_with_pad()
        };
        assert_eq!(without_asking.exposure(), Exposure::UnmappedXinput);
        for (owner, refused) in [
            (Owner::Foreign, Exposure::UnmappedXinput),
            (Owner::Session(1), Exposure::OtherSession),
        ] {
            let mut other = sample_with_pad();
            other.pads.as_mut().unwrap().insert(vec![3, 0], owner);
            assert_eq!(other.exposure(), refused);
            assert!(matches!(
                stable(|| Some(sample_with_pad()), || Some(other)),
                Err(Exposure::Changed)
            ));
        }
    }

    #[test]
    fn a_pad_kept_to_another_session_is_no_change_and_is_known_by_name() {
        let before = sample_with_pad();
        assert_eq!(before.unreadable().collect::<Vec<_>>(), [&[2, 0][..]]);
        // The stream at the PC ends, and another one's controller is plugged in.
        let mut after = sample_with_pad();
        let pads = after.pads.as_mut().unwrap();
        pads.remove(&vec![2, 0]);
        pads.insert(vec![4, 0], Owner::Hidden);
        pads.insert(vec![5, 0], Owner::Hidden);
        assert!(stable(|| Some(sample_with_pad()), || Some(after)).is_ok());
        // The game's own pad is another matter, and so is a session without one.
        let mut gone = sample_with_pad();
        gone.pads.as_mut().unwrap().remove(&vec![1, 0]);
        assert!(before != gone);
        let unasked = Snapshot {
            pads: None,
            ..sample_with_pad()
        };
        let none = Snapshot {
            pads: Some(BTreeMap::new()),
            ..sample_with_pad()
        };
        assert!(unasked != none);
    }

    #[test]
    fn identical_counts_never_hide_a_device_or_session_change() {
        let read = || Some(sample_device());
        assert_eq!(
            stable(read, read).unwrap().exposure(),
            Exposure::SessionScoped
        );
        assert!(matches!(stable(read, || None), Err(Exposure::Unknown)));
        assert!(matches!(
            stable(|| None, || panic!()),
            Err(Exposure::Unknown)
        ));
        for change in [
            |s: &mut Snapshot| s.session += 1,
            |s: &mut Snapshot| s.slots = 1,
            |s: &mut Snapshot| s.collections.values_mut().next().unwrap().handle += 1,
            |s: &mut Snapshot| s.collections.values_mut().next().unwrap().usage = 4,
            |s: &mut Snapshot| s.collections.values_mut().next().unwrap().owner = None,
            |s: &mut Snapshot| {
                let item = s.collections.pop_first().unwrap().1;
                s.collections.insert(vec![2, 0], item);
            },
        ] {
            let mut other = sample_device();
            change(&mut other);
            assert!(matches!(
                stable(read, || Some(other)),
                Err(Exposure::Changed)
            ));
        }
    }
}
