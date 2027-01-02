// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT

//! Safe wrappers around UMDF2 `WDFREQUEST`, `WDFQUEUE`, `WDFDEVICE` properties, and HID IOCTLs.

use core::mem::size_of;

use rubylight_vgamepad_proto::guid_fields;
pub use rubylight_vgamepad_proto::vhid_pad::{
    IOCTL_HID_GET_DEVICE_ATTRIBUTES, IOCTL_HID_GET_DEVICE_DESCRIPTOR,
    IOCTL_HID_GET_REPORT_DESCRIPTOR, IOCTL_HID_GET_STRING, IOCTL_HID_READ_REPORT,
    IOCTL_HID_WRITE_REPORT, IOCTL_UMDF_HID_GET_FEATURE, IOCTL_UMDF_HID_GET_INPUT_REPORT,
    IOCTL_UMDF_HID_SET_FEATURE, IOCTL_UMDF_HID_SET_OUTPUT_REPORT,
};
use rubylight_vgamepad_proto::vhid_pad::{
    MAX_REPORT_LEN, MAX_SET_FEATURE_LEN, clamp_feature_len, clamp_report_len,
};
use wdk_sys::{
    DEVPROPKEY, DEVPROPTYPE, GUID, NTSTATUS, ULONG, WDF_DEVICE_PROPERTY_DATA,
    WDF_NO_OBJECT_ATTRIBUTES, WDFDEVICE, WDFMEMORY, WDFQUEUE, WDFREQUEST,
    call_unsafe_wdf_function_binding,
};

use crate::{STATUS_BUFFER_TOO_SMALL, nt_success};

/// `DEVICE_REGISTRY_PROPERTY` values (`wdm.h`):
/// `DevicePropertyHardwareID = 1`, `DevicePropertyLocationInformation = 10`.
pub const DEVICE_PROPERTY_HARDWARE_ID: i32 = 1;
pub const DEVICE_PROPERTY_LOCATION_INFORMATION: i32 = 10;

/// Ownership token around a live `WDFREQUEST` guaranteeing single completion.
pub struct Request {
    raw: WDFREQUEST,
    output_len: usize,
}

impl Request {
    /// Wrap a framework request belonging to the current callback invocation.
    ///
    /// # Safety
    /// `raw` must be a live, incomplete `WDFREQUEST` owned by this callback.
    pub unsafe fn new(raw: WDFREQUEST, output_len: usize) -> Self {
        Self { raw, output_len }
    }

    pub fn raw(&self) -> WDFREQUEST {
        self.raw
    }

    /// Output buffer byte length reported by WDF.
    pub fn output_len(&self) -> usize {
        self.output_len
    }

    /// Opaque handle key from `WdfRequestGetFileObject` (`0` if `mshidumdf` omitted a file object).
    pub fn file_object_key(&self) -> usize {
        // SAFETY: `self.raw` is a live callback request.
        let file = unsafe { call_unsafe_wdf_function_binding!(WdfRequestGetFileObject, self.raw) };
        file as usize
    }

    /// Complete the request with `status` and zero information bytes.
    pub fn complete(self, status: NTSTATUS) {
        // SAFETY: `self.raw` is incomplete and uniquely owned by `self`.
        unsafe { call_unsafe_wdf_function_binding!(WdfRequestComplete, self.raw, status) };
    }

    /// Complete the request with `status` and exact clamped information byte count.
    pub fn complete_with_info(self, status: NTSTATUS, info: usize) {
        // SAFETY: `self.raw` is incomplete and uniquely owned by `self`.
        unsafe {
            call_unsafe_wdf_function_binding!(
                WdfRequestCompleteWithInformation,
                self.raw,
                status,
                info as u64
            )
        };
    }

    /// Forward this request to `queue` (transfers ownership to WDF on success).
    pub fn forward_to_queue(self, queue: WDFQUEUE) -> Result<(), (Self, NTSTATUS)> {
        // SAFETY: `self.raw` is live and `queue` is a live manual WDFQUEUE.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(WdfRequestForwardToIoQueue, self.raw, queue)
        };
        if nt_success(st) {
            Ok(())
        } else {
            Err((self, st))
        }
    }

    /// Copy up to 64 clamped input bytes into a stack buffer (`WRITE_REPORT` / `SET_OUTPUT_REPORT`).
    pub fn read_clamped_input(&self) -> Result<(usize, [u8; MAX_REPORT_LEN]), NTSTATUS> {
        let mut mem: WDFMEMORY = core::ptr::null_mut();
        // SAFETY: `self.raw` is live; `mem` receives the input WDFMEMORY handle.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(WdfRequestRetrieveInputMemory, self.raw, &mut mem)
        };
        if !nt_success(st) {
            return Err(st);
        }
        let mut len: usize = 0;
        // SAFETY: `mem` is valid while `self.raw` stays uncompleted.
        let ptr = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) }
            .cast_const()
            .cast::<u8>();
        let clamped = clamp_report_len(len);
        let mut out = [0u8; MAX_REPORT_LEN];
        if clamped > 0 && !ptr.is_null() {
            // SAFETY: `ptr` points to at least `clamped <= len` readable bytes.
            let slice = unsafe { core::slice::from_raw_parts(ptr, clamped) };
            out[..clamped].copy_from_slice(slice);
        }
        Ok((clamped, out))
    }

    /// Copy up to 65 clamped input bytes into a stack buffer (`SET_FEATURE`: Steam Deck
    /// unnumbered 64-byte feature reports include a leading `0x00` report ID byte).
    pub fn read_clamped_feature_input(
        &self,
    ) -> Result<(usize, [u8; MAX_SET_FEATURE_LEN]), NTSTATUS> {
        let mut mem: WDFMEMORY = core::ptr::null_mut();
        // SAFETY: `self.raw` is live; `mem` receives the input WDFMEMORY handle.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(WdfRequestRetrieveInputMemory, self.raw, &mut mem)
        };
        if !nt_success(st) {
            return Err(st);
        }
        let mut len: usize = 0;
        // SAFETY: `mem` is valid while `self.raw` stays uncompleted.
        let ptr = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) }
            .cast_const()
            .cast::<u8>();
        let clamped = clamp_feature_len(len);
        let mut out = [0u8; MAX_SET_FEATURE_LEN];
        if clamped > 0 && !ptr.is_null() {
            // SAFETY: `ptr` points to at least `clamped <= len` readable bytes.
            let slice = unsafe { core::slice::from_raw_parts(ptr, clamped) };
            out[..clamped].copy_from_slice(slice);
        }
        Ok((clamped, out))
    }

    /// Read the 1-byte report ID placed by `mshidumdf` in the input buffer of
    /// `IOCTL_UMDF_HID_GET_FEATURE`. Returns `None` if input memory is missing or empty.
    pub fn read_input_first_byte(&self) -> Option<u8> {
        let mut mem: WDFMEMORY = core::ptr::null_mut();
        // SAFETY: `self.raw` is live.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(WdfRequestRetrieveInputMemory, self.raw, &mut mem)
        };
        if !nt_success(st) {
            return None;
        }
        let mut len: usize = 0;
        // SAFETY: `mem` is valid.
        let ptr = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) }
            .cast_const()
            .cast::<u8>();
        if ptr.is_null() || len == 0 {
            return None;
        }
        // SAFETY: `len >= 1` and `ptr` is non-null.
        Some(unsafe { *ptr })
    }

    /// Copy `src` into the request's output buffer and return `src.len()`.
    pub fn copy_to_output(&self, src: &[u8]) -> Result<usize, NTSTATUS> {
        let mut mem: WDFMEMORY = core::ptr::null_mut();
        // SAFETY: `self.raw` is live; `mem` receives the output WDFMEMORY handle.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(WdfRequestRetrieveOutputMemory, self.raw, &mut mem)
        };
        if !nt_success(st) {
            return Err(st);
        }
        let mut len: usize = 0;
        // SAFETY: `mem` is valid.
        let _ = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) };
        if len < src.len() {
            return Err(STATUS_BUFFER_TOO_SMALL);
        }
        // SAFETY: `mem` has at least `src.len()` writable bytes and `src` is a live slice.
        let st = unsafe {
            call_unsafe_wdf_function_binding!(
                WdfMemoryCopyFromBuffer,
                mem,
                0usize,
                src.as_ptr().cast_mut().cast(),
                src.len()
            )
        };
        if !nt_success(st) {
            return Err(st);
        }
        Ok(src.len())
    }
}

/// Pop one pended request from a manual `WDFQUEUE`.
///
/// # Safety
/// `queue` must be a live manual `WDFQUEUE`.
pub unsafe fn retrieve_next_request(queue: WDFQUEUE) -> Option<Request> {
    let mut raw: WDFREQUEST = core::ptr::null_mut();
    // SAFETY: `queue` is live per caller contract.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfIoQueueRetrieveNextRequest, queue, &mut raw)
    };
    if nt_success(st) && !raw.is_null() {
        // SAFETY: `raw` was just popped from `queue` and is owned by the caller.
        Some(unsafe { Request::new(raw, 0) })
    } else {
        None
    }
}

/// Synchronously pause a manual `WDFQUEUE` across `EvtDeviceSelfManagedIoSuspend`.
///
/// # Safety
/// `queue` must be a live `WDFQUEUE`.
pub unsafe fn stop_queue_sync(queue: WDFQUEUE) {
    // SAFETY: `queue` is live per caller contract.
    unsafe { call_unsafe_wdf_function_binding!(WdfIoQueueStopSynchronously, queue) };
}

/// Resume a paused manual `WDFQUEUE` on `EvtDeviceSelfManagedIoRestart`.
///
/// # Safety
/// `queue` must be a live `WDFQUEUE`.
pub unsafe fn start_queue(queue: WDFQUEUE) {
    // SAFETY: `queue` is live per caller contract.
    unsafe { call_unsafe_wdf_function_binding!(WdfIoQueueStart, queue) };
}

/// Synchronously purge and cancel all queued requests on cleanup or surprise removal.
///
/// # Safety
/// `queue` must be a live `WDFQUEUE`.
pub unsafe fn purge_queue_sync(queue: WDFQUEUE) {
    // SAFETY: `queue` is live per caller contract.
    unsafe { call_unsafe_wdf_function_binding!(WdfIoQueuePurgeSynchronously, queue) };
}

/// Extract the 16-bit string ID from an `IOCTL_HID_GET_STRING` request.
/// Returns `None` if `mshidumdf` input memory is absent or shorter than 2 bytes.
pub fn hid_string_id(request: &Request) -> Option<u16> {
    let mut mem: WDFMEMORY = core::ptr::null_mut();
    // SAFETY: `request.raw` is live.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(WdfRequestRetrieveInputMemory, request.raw(), &mut mem)
    };
    if !nt_success(st) {
        return None;
    }
    let mut len: usize = 0;
    // SAFETY: `mem` is valid.
    let ptr = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) }
        .cast_const()
        .cast::<u8>();
    if ptr.is_null() || len < 2 {
        return None;
    }
    // SAFETY: `len >= 2` and `ptr` is non-null.
    let b = unsafe { core::slice::from_raw_parts(ptr, 2) };
    Some(u16::from_le_bytes([b[0], b[1]]))
}

/// Query a legacy UTF-16 `DEVICE_REGISTRY_PROPERTY` on `device`.
///
/// # Safety
/// `device` must be a live `WDFDEVICE`.
pub unsafe fn query_registry_property_utf16(device: WDFDEVICE, prop: i32) -> Option<String> {
    let mut mem: WDFMEMORY = core::ptr::null_mut();
    // SAFETY: `device` is live; WDF allocates `mem` which we delete below.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceAllocAndQueryProperty,
            device,
            prop,
            0,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut mem
        )
    };
    if !nt_success(st) || mem.is_null() {
        return None;
    }
    let result = utf16_from_wdf_memory(mem);
    // SAFETY: `mem` was allocated by `WdfDeviceAllocAndQueryProperty` above.
    unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, mem.cast()) };
    result
}

/// Query a Unified Property Model (`DEVPROPKEY`) UTF-16 string property on `device`.
///
/// # Safety
/// `device` must be a live `WDFDEVICE`.
pub unsafe fn query_devprop_utf16(device: WDFDEVICE, uuid: u128, pid: u32) -> Option<String> {
    let (d1, d2, d3, d4) = guid_fields(uuid);
    let key = DEVPROPKEY {
        fmtid: GUID {
            Data1: d1,
            Data2: d2,
            Data3: d3,
            Data4: d4,
        },
        pid,
    };
    let mut data = WDF_DEVICE_PROPERTY_DATA {
        Size: size_of::<WDF_DEVICE_PROPERTY_DATA>() as ULONG,
        PropertyKey: &key,
        Lcid: 0,
        Flags: 0,
    };
    let mut mem: WDFMEMORY = core::ptr::null_mut();
    let mut prop_type: DEVPROPTYPE = 0;
    // SAFETY: `device` is live; `data` points to `key` which outlives the call.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceAllocAndQueryPropertyEx,
            device,
            &mut data,
            0,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut mem,
            &mut prop_type
        )
    };
    if !nt_success(st) || mem.is_null() {
        return None;
    }
    let result = utf16_from_wdf_memory(mem);
    // SAFETY: `mem` was allocated by `WdfDeviceAllocAndQueryPropertyEx` above.
    unsafe { call_unsafe_wdf_function_binding!(WdfObjectDelete, mem.cast()) };
    result
}

fn utf16_from_wdf_memory(mem: WDFMEMORY) -> Option<String> {
    let mut len: usize = 0;
    // SAFETY: `mem` is a valid `WDFMEMORY`.
    let ptr = unsafe { call_unsafe_wdf_function_binding!(WdfMemoryGetBuffer, mem, &mut len) }
        .cast_const()
        .cast::<u8>();
    if ptr.is_null() || len < 2 {
        return None;
    }
    // SAFETY: `ptr` points to `len` readable bytes inside `mem`.
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    let mut units = Vec::with_capacity(len / 2);
    for &[lo, hi] in bytes.as_chunks::<2>().0 {
        units.push(u16::from_le_bytes([lo, hi]));
    }
    // Preserve interior NULs as newlines so multi-sz hardware IDs remain parseable.
    let cleaned: Vec<u16> = units
        .into_iter()
        .map(|u| if u == 0 { b'\n' as u16 } else { u })
        .collect();
    let text = String::from_utf16_lossy(&cleaned);
    let trimmed = text.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}
