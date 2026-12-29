//! The XInput devices of this PC, as Windows lists and opens them.

use crate::pads::{Bus, Pad};
use rubylight_vgamepad_proto::xinput::wire::INTERFACE_GUID;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
            CM_Get_Device_Interface_ListW, CR_SUCCESS,
        },
        Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, HMODULE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
                GetModuleHandleExW,
            },
            RemoteDesktop::ProcessIdToSessionId,
            Threading::GetCurrentProcessId,
        },
    },
    core::{GUID, PCWSTR},
};

/// The class of device every XInput library looks for.
const XUSB: GUID = GUID::from_u128(INTERFACE_GUID);

/// Keeps the library or program that holds `inside` loaded until its process ends. A game may
/// load and free its XInput library many times. The pads a freed library still held open would
/// stay open, and the driver gives one process only so many.
pub fn stay_loaded(inside: *const std::ffi::c_void) {
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    let mut module = HMODULE::default();
    // SAFETY: with FROM_ADDRESS the name is an address, which Windows only looks up, and
    // `module` receives the answer. Without one the library is merely not kept.
    let _ = unsafe { GetModuleHandleExW(flags, PCWSTR(inside.cast()), &mut module) };
}

/// The devices of the PC this process runs on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Windows;

impl Bus for Windows {
    type Pad = OwnedHandle;

    fn session(&self) -> Option<u32> {
        let mut session = 0;
        // SAFETY: `session` receives the answer about this very process.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok()?;
        (!matches!(session, 0 | u32::MAX)).then_some(session)
    }

    fn paths(&self) -> Option<Vec<Vec<u16>>> {
        let mut len = 0;
        // SAFETY: no device is named, and `len` receives the size in characters.
        let found = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                &XUSB,
                PCWSTR::null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if found != CR_SUCCESS || !(1..=65536).contains(&len) {
            return None;
        }
        let mut list = vec![0u16; len as usize];
        // SAFETY: as above; `list` has the size Windows asked for.
        let found = unsafe {
            CM_Get_Device_Interface_ListW(
                &XUSB,
                PCWSTR::null(),
                &mut list,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        // A list of strings that ends with an empty one.
        (found == CR_SUCCESS && list.ends_with(&[0])).then(|| {
            list.split(|&unit| unit == 0)
                .take_while(|path| !path.is_empty())
                .map(<[u16]>::to_vec)
                .collect()
        })
    }

    fn open(&self, path: &[u16]) -> Option<OwnedHandle> {
        if path.contains(&0) {
            return None;
        }
        let path: Vec<u16> = path.iter().copied().chain([0]).collect();
        // SAFETY: `path` is terminated, and the new handle goes to its only owner.
        unsafe {
            let handle = CreateFileW(
                PCWSTR(path.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .ok()?;
            Some(OwnedHandle::from_raw_handle(handle.0))
        }
    }
}

impl Pad for OwnedHandle {
    fn ask(&self, code: u32, input: &[u8], reply: &mut [u8]) -> Option<usize> {
        let mut written = 0;
        // SAFETY: both buffers live through this synchronous call, with their own lengths.
        unsafe {
            DeviceIoControl(
                HANDLE(self.as_raw_handle()),
                code,
                (!input.is_empty()).then_some(input.as_ptr().cast()),
                input.len() as u32,
                (!reply.is_empty()).then_some(reply.as_mut_ptr().cast()),
                reply.len() as u32,
                Some(&mut written),
                None,
            )
        }
        .ok()?;
        Some(written as usize)
    }
}
