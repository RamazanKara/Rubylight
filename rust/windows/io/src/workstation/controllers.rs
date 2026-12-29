//! Read-only game controller checks for the calling Windows session.
//! No input registration, reports, buttons or vibration, and no device is
//! opened but Rubylight's own pads, to ask whose they are. Only a background
//! game's worker reads its one private pad once, to prove that the pad
//! arrives there ([`only_pad`]), or reads it through Rubylight's own XInput
//! library if the game does ([`own_pad`]).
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

pub use butterpollo_session::workstation::game::controllers::{Exposure, PadReader};
use butterpollo_session::workstation::game::{controllers::Owner, pad::State};

#[derive(PartialEq, Eq)]
struct Collection {
    handle: usize,
    usage: u16,
    owner: Option<u32>,
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    session: u32,
    slots: u8,
    collections: BTreeMap<Vec<u16>, Collection>,
    /// Whose each XInput device is, for a session that has a private pad.
    pads: Option<BTreeMap<Vec<u16>, Owner>>,
    /// How the game of this session reads its pad, which says what counts.
    reader: PadReader,
}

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

/// [`only_pad`] for a game that reads through Rubylight's own XInput library:
/// what that library reads from the only pad of this session, with the code
/// the game will run. Guide is no button of `XInputGetState`.
pub(super) fn own_pad() -> Option<State> {
    butterpollo_own_pad::only_pad().map(|pad| State {
        buttons: pad.buttons & !butterpollo_own_pad::GUIDE,
        triggers: [pad.left_trigger, pad.right_trigger],
        sticks: [pad.left_x, pad.left_y, pad.right_x, pad.right_y],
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
    fn exposure(&self) -> Exposure {
        let collections = self.collections.values().map(|device| device.owner);
        match (&self.pads, self.reader) {
            (Some(pads), PadReader::OwnLibrary) => {
                Exposure::with_own_reader(self.session, pads.values().copied())
            }
            (None, PadReader::OwnLibrary) => Exposure::Unknown,
            (None, PadReader::Windows) => {
                Exposure::classify(self.session, collections, self.slots != 0)
            }
            (Some(pads), PadReader::Windows) => Exposure::with_private_pad(
                self.session,
                collections,
                pads.values().copied(),
                self.slots.count_ones() as usize,
            ),
        }
    }

    /// The name of the one pad a game with the library reads.
    fn own_pad(&self) -> Option<&[u16]> {
        let mut own = (self.pads.iter().flatten())
            .filter(|(_, owner)| **owner == Owner::Session(self.session));
        let (name, _) = own.next()?;
        own.next().is_none().then_some(name.as_slice())
    }
}

/// [`sample`] for the session of a game that reads its pad through Rubylight's
/// own XInput library. Only our pads that this session may read count, and
/// nothing else is listed or asked: the library opens no other device, so a
/// controller at the PC is none of the game's players.
fn sample_own_pads() -> Option<Snapshot> {
    let session = current_session()
        .ok()
        .filter(|id| !matches!(*id, 0 | u32::MAX))?;
    let interfaces = device_interfaces(&XUSB, None)?;
    own_pads(
        session,
        interfaces.into_iter().map(|path| {
            let owner = pad_owner(&path);
            (path, owner)
        }),
    )
}

/// A pad of ours that gives no answer is one that is coming or going. Beside
/// the session's own pad it is another's, which comes and goes beside the
/// game. Without the own pad it may be that very pad: `None`, and the caller
/// looks again instead of ending the game over one late answer.
fn own_pads(
    session: u32,
    interfaces: impl Iterator<Item = (Vec<u16>, Option<Owner>)>,
) -> Option<Snapshot> {
    let mut silent = false;
    let pads: BTreeMap<_, _> = interfaces
        .filter_map(|(path, owner)| match owner {
            Some(owner @ Owner::Session(_)) => Some((path, owner)),
            Some(Owner::Hidden | Owner::Foreign) => None,
            None => {
                silent = true;
                None
            }
        })
        .collect();
    if silent && !pads.values().any(|owner| *owner == Owner::Session(session)) {
        return None;
    }
    Some(Snapshot {
        session,
        slots: 0,
        collections: BTreeMap::new(),
        pads: Some(pads),
        reader: PadReader::OwnLibrary,
    })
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
        reader: PadReader::Windows,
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
            reader: PadReader::Windows,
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
            reader: PadReader::Windows,
        }
    }

    #[test]
    fn a_game_with_the_library_is_told_only_about_its_own_pad() {
        let seen = |pads: &[(u16, Option<Owner>)]| {
            own_pads(2, pads.iter().map(|(name, owner)| (vec![*name, 0], *owner)))
        };
        let look = |pads: &[(u16, Option<Owner>)]| seen(pads).unwrap();
        let alone = look(&[(1, Some(Owner::Session(2)))]);
        assert_eq!(alone.exposure(), Exposure::SessionScoped);
        assert_eq!(alone.own_pad(), Some(&[1, 0][..]));
        // A controller at the PC, a pad of another stream there, another game's pad and one
        // that is just coming: the same look.
        let beside = look(&[
            (7, Some(Owner::Foreign)),
            (1, Some(Owner::Session(2))),
            (3, Some(Owner::Hidden)),
            (4, None),
        ]);
        assert!(alone == beside);
        assert!(stable(|| Some(alone), || Some(beside)).is_ok());

        let gone = look(&[(7, Some(Owner::Foreign)), (3, Some(Owner::Hidden))]);
        assert_eq!(gone.exposure(), Exposure::Changed);
        assert_eq!(gone.own_pad(), None);
        // A pad that gives no answer may be the game's own while that one is not seen: no
        // look at all, and the next one decides.
        assert!(seen(&[(7, Some(Owner::Foreign)), (1, None)]).is_none());
        let late = stable(
            || seen(&[(1, Some(Owner::Session(2)))]),
            || seen(&[(1, None)]),
        );
        assert!(late == Err(Exposure::Unknown));
        // The same pad under another name is another pad.
        let renamed = look(&[(5, Some(Owner::Session(2)))]);
        assert_eq!(renamed.exposure(), Exposure::SessionScoped);
        assert!(renamed != look(&[(1, Some(Owner::Session(2)))]));
        let two = look(&[(1, Some(Owner::Session(2))), (5, Some(Owner::Session(2)))]);
        assert_eq!(two.exposure(), Exposure::UnmappedXinput);
        assert_eq!(two.own_pad(), None);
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
