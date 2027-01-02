// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT
//
// UMDF2 `mshidumdf` virtual HID minidriver for Rubylight.
// Sealed-channel concepts, DualSense Edge descriptor, and Steam Deck feature replies adapted from
// Punktfunk (https://git.unom.io/unom/punktfunk, Copyright (c) 2026 unom - Enrico Bühler, MIT OR
// Apache-2.0) paired with Nonary/libvirtualgamepad DualSense profiles (Chase Payne, MIT) and
// Rubylight security hardening (read-only random-suffix mailbox, host challenge-response proof,
// owner+DACL section checks, one-shot adoption, suspend/restart & surprise-removal teardown,
// clamped lengths, and bounded output rate).

//! Rubylight UMDF2 `mshidumdf` virtual HID minidriver (`rubylight_vhid.dll`).

#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::all)]
#![allow(linker_messages)]

mod channel;
mod wdf;

use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rubylight_vgamepad_proto::vhid_pad::{
    DUALSENSE_NEUTRAL, FeatureState, GetFeatureAction, HID_FEATURE_REPORT_CHANNEL_PROOF,
    MAILBOX_SUFFIX_PROPKEY_GUID, MAILBOX_SUFFIX_PROPKEY_PID, OutputAdmit, OutputRateLimiter,
    PadKind, REPORT_PERIOD_US, STATUS_NO_PAD_IDENTITY, SetFeatureAction,
    extract_dualsense_host_timestamp, format_mailbox_name_from_hex, pad_kind_from_hwids,
    parse_pad_index_location, report_valid_for_kind, resolve_hid_string, serve_due,
    stamp_report_clock,
};
use wdk_sys::{
    NTSTATUS, PCUNICODE_STRING, PDRIVER_OBJECT, PWDFDEVICE_INIT, ULONG, WDF_DRIVER_CONFIG,
    WDF_IO_QUEUE_CONFIG, WDF_NO_HANDLE, WDF_NO_OBJECT_ATTRIBUTES, WDF_PNPPOWER_EVENT_CALLBACKS,
    WDFDEVICE, WDFDRIVER, WDFQUEUE, WDFQUEUE__, WDFREQUEST, call_unsafe_wdf_function_binding,
};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread, INFINITE,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_TIME_CRITICAL, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};

use crate::channel::ChannelClient;
use crate::wdf::{
    DEVICE_PROPERTY_HARDWARE_ID, DEVICE_PROPERTY_LOCATION_INFORMATION,
    IOCTL_HID_GET_DEVICE_ATTRIBUTES, IOCTL_HID_GET_DEVICE_DESCRIPTOR,
    IOCTL_HID_GET_REPORT_DESCRIPTOR, IOCTL_HID_GET_STRING, IOCTL_HID_READ_REPORT,
    IOCTL_HID_WRITE_REPORT, IOCTL_UMDF_HID_GET_FEATURE, IOCTL_UMDF_HID_GET_INPUT_REPORT,
    IOCTL_UMDF_HID_SET_FEATURE, IOCTL_UMDF_HID_SET_OUTPUT_REPORT, Request,
};

pub const STATUS_SUCCESS: NTSTATUS = 0x0000_0000u32 as i32;
pub const STATUS_NOT_IMPLEMENTED: NTSTATUS = 0xC000_0002u32 as i32;
pub const STATUS_INVALID_PARAMETER: NTSTATUS = 0xC000_000Du32 as i32;
pub const STATUS_INVALID_DEVICE_REQUEST: NTSTATUS = 0xC000_0010u32 as i32;
pub const STATUS_ACCESS_DENIED: NTSTATUS = 0xC000_0022u32 as i32;
pub const STATUS_BUFFER_TOO_SMALL: NTSTATUS = 0xC000_0023u32 as i32;
pub const STATUS_INSUFFICIENT_RESOURCES: NTSTATUS = 0xC000_009Au32 as i32;
pub const STATUS_DEVICE_REMOVED: NTSTATUS = 0xC000_02B6u32 as i32;

const TIMER_PERIOD_MS: u64 = 2;
const PUMP_EVERY_N_TICKS: u32 = 4;

#[inline]
pub const fn nt_success(status: NTSTATUS) -> bool {
    status >= 0
}

// Per-device statics: `UmdfHostProcessSharing = ProcessSharingDisabled` guarantees one pad
// device per dedicated `WUDFHost.exe` process.
static PAD_KIND: AtomicU8 = AtomicU8::new(PadKind::DualSense.devtype());
static PAD_INDEX: AtomicU8 = AtomicU8::new(0);
static MANUAL_QUEUE: AtomicPtr<WDFQUEUE__> = AtomicPtr::new(core::ptr::null_mut());
static CHANNEL: ChannelClient = ChannelClient::new();
static INPUT_REPORT: Mutex<[u8; 64]> = Mutex::new(DUALSENSE_NEUTRAL);
static FEATURES: Mutex<FeatureState> = Mutex::new(FeatureState::new());
static OUTPUT_LIMITER: Mutex<OutputRateLimiter> = Mutex::new(OutputRateLimiter::new());
static PENDING_OUTPUT: Mutex<Option<(usize, [u8; 64])>> = Mutex::new(None);
static REPORT_SERIAL: AtomicU32 = AtomicU32::new(1);
static HOST_TIMESTAMP: AtomicU32 = AtomicU32::new(0);
static EPOCH: OnceLock<Instant> = OnceLock::new();
static TICKER_STOP: AtomicBool = AtomicBool::new(false);
static TICKER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn current_kind() -> PadKind {
    PadKind::from_devtype(PAD_KIND.load(Ordering::Acquire)).unwrap_or(PadKind::DualSense)
}

fn elapsed_us() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn start_ticker() -> NTSTATUS {
    TICKER_STOP.store(false, Ordering::SeqCst);
    let mut guard = TICKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_some() {
        return STATUS_SUCCESS;
    }
    match std::thread::Builder::new()
        .name("rl-vhid-tick".into())
        .spawn(tick_loop)
    {
        Ok(handle) => {
            *guard = Some(handle);
            STATUS_SUCCESS
        }
        Err(_) => STATUS_INSUFFICIENT_RESOURCES,
    }
}

fn stop_ticker() {
    TICKER_STOP.store(true, Ordering::SeqCst);
    let handle = TICKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(handle) = handle {
        let _ = handle.join();
    }
}

fn publish_or_latch_output(report: &[u8]) {
    if !CHANNEL.publish_output(report) && !report.is_empty() {
        let n = report.len().min(64);
        let mut buf = [0u8; 64];
        buf[..n].copy_from_slice(&report[..n]);
        *PENDING_OUTPUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((n, buf));
    }
}

/// UMDF driver entry point invoked by `WdfDriverStubUm`.
///
/// # Safety
/// Called by the WDF reflector with valid framework `driver` and `registry_path` pointers.
#[unsafe(export_name = "DriverEntry")]
pub unsafe extern "system" fn driver_entry(
    driver: PDRIVER_OBJECT,
    registry_path: PCUNICODE_STRING,
) -> NTSTATUS {
    let mut cfg = WDF_DRIVER_CONFIG {
        Size: size_of::<WDF_DRIVER_CONFIG>() as ULONG,
        EvtDriverDeviceAdd: Some(evt_driver_device_add),
        ..Default::default()
    };
    let mut h_driver: WDFDRIVER = WDF_NO_HANDLE as WDFDRIVER;
    // SAFETY: framework supplied valid `driver` and `registry_path`; `cfg` lives on stack.
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDriverCreate,
            driver,
            registry_path,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut cfg,
            &mut h_driver
        )
    }
}

unsafe extern "C" fn evt_driver_device_add(
    _driver: WDFDRIVER,
    mut device_init: PWDFDEVICE_INIT,
) -> NTSTATUS {
    // `mshidumdf.sys` is the FDO above us; we are its UMDF lower filter.
    // SAFETY: `device_init` is live during `EvtDriverDeviceAdd`.
    unsafe { call_unsafe_wdf_function_binding!(WdfFdoInitSetFilter, device_init) };

    // Hook Init, Restart, Suspend, Cleanup, and SurpriseRemoval so sleep/resume cleanly pauses
    // and restarts `tick_loop` + `MANUAL_QUEUE`, while teardown purges and detaches `MANUAL_QUEUE`.
    let mut pnp = WDF_PNPPOWER_EVENT_CALLBACKS {
        Size: size_of::<WDF_PNPPOWER_EVENT_CALLBACKS>() as ULONG,
        EvtDeviceSelfManagedIoInit: Some(evt_self_managed_io_init),
        EvtDeviceSelfManagedIoRestart: Some(evt_self_managed_io_restart),
        EvtDeviceSelfManagedIoSuspend: Some(evt_self_managed_io_suspend),
        EvtDeviceSelfManagedIoCleanup: Some(evt_self_managed_io_cleanup),
        EvtDeviceSurpriseRemoval: Some(evt_surprise_removal),
        ..Default::default()
    };
    // SAFETY: `device_init` and `pnp` are valid initialized locals.
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceInitSetPnpPowerEventCallbacks,
            device_init,
            &mut pnp
        )
    };

    let mut device: WDFDEVICE = core::ptr::null_mut();
    // SAFETY: `device_init` transfers to WDF on success; `device` receives the handle.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceCreate,
            &mut device_init,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut device
        )
    };
    if !nt_success(st) {
        return st;
    }

    // Resolve identity strictly from this devnode's Hardware IDs; refuse unknown IDs.
    // SAFETY: `device` was just created and is live.
    let hwids = unsafe { wdf::query_registry_property_utf16(device, DEVICE_PROPERTY_HARDWARE_ID) };
    let Some(kind) = hwids.as_deref().and_then(pad_kind_from_hwids) else {
        return STATUS_NO_PAD_IDENTITY;
    };
    PAD_KIND.store(kind.devtype(), Ordering::Release);
    *INPUT_REPORT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = *kind.neutral_report();

    // Read pad index from LocationInfo (`DevicePropertyLocationInformation = 10`).
    // SAFETY: `device` is live.
    let location =
        unsafe { wdf::query_registry_property_utf16(device, DEVICE_PROPERTY_LOCATION_INFORMATION) };
    let Some(pad_index) = location.as_deref().and_then(parse_pad_index_location) else {
        return STATUS_NO_PAD_IDENTITY;
    };
    PAD_INDEX.store(pad_index, Ordering::Release);

    // Read the random 128-bit mailbox suffix from SwDeviceCreate's custom DEVPROPERTY.
    // SAFETY: `device` is live.
    let suffix = unsafe {
        wdf::query_devprop_utf16(
            device,
            MAILBOX_SUFFIX_PROPKEY_GUID,
            MAILBOX_SUFFIX_PROPKEY_PID,
        )
    };
    let Some(mailbox_name) = suffix.as_deref().and_then(format_mailbox_name_from_hex) else {
        return STATUS_NO_PAD_IDENTITY;
    };
    CHANNEL.init(pad_index, mailbox_name);

    // Default parallel queue for HID IOCTLs (`NumberOfPresentedRequests = u32::MAX`).
    let mut qcfg = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        DispatchType: wdk_sys::_WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchParallel,
        PowerManaged: wdk_sys::_WDF_TRI_STATE::WdfUseDefault,
        DefaultQueue: 1,
        EvtIoDeviceControl: Some(evt_io_device_control),
        ..Default::default()
    };
    qcfg.Settings.Parallel.NumberOfPresentedRequests = u32::MAX;
    let mut default_queue: WDFQUEUE = core::ptr::null_mut();
    // SAFETY: `device` is live; `qcfg` is initialized.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfIoQueueCreate,
            device,
            &mut qcfg,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut default_queue
        )
    };
    if !nt_success(st) {
        return st;
    }

    // Manual queue for pended `IOCTL_HID_READ_REPORT` requests completed by `tick_loop`.
    let mut mcfg = WDF_IO_QUEUE_CONFIG {
        Size: size_of::<WDF_IO_QUEUE_CONFIG>() as ULONG,
        DispatchType: wdk_sys::_WDF_IO_QUEUE_DISPATCH_TYPE::WdfIoQueueDispatchManual,
        PowerManaged: wdk_sys::_WDF_TRI_STATE::WdfUseDefault,
        ..Default::default()
    };
    let mut manual_queue: WDFQUEUE = core::ptr::null_mut();
    // SAFETY: `device` is live; `mcfg` is initialized.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfIoQueueCreate,
            device,
            &mut mcfg,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut manual_queue
        )
    };
    if !nt_success(st) {
        return st;
    }
    MANUAL_QUEUE.store(manual_queue, Ordering::SeqCst);
    let _ = EPOCH.set(Instant::now());
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_self_managed_io_init(_device: WDFDEVICE) -> NTSTATUS {
    start_ticker()
}

unsafe extern "C" fn evt_self_managed_io_restart(_device: WDFDEVICE) -> NTSTATUS {
    let queue = MANUAL_QUEUE.load(Ordering::Acquire);
    if !queue.is_null() {
        // SAFETY: `MANUAL_QUEUE` remains live across suspend/restart until cleanup/removal.
        unsafe { wdf::start_queue(queue) };
    }
    start_ticker()
}

unsafe extern "C" fn evt_self_managed_io_suspend(_device: WDFDEVICE) -> NTSTATUS {
    stop_ticker();
    let queue = MANUAL_QUEUE.load(Ordering::Acquire);
    if !queue.is_null() {
        // SAFETY: `queue` is live and `tick_loop` has exited; pause without detaching so
        // `evt_self_managed_io_restart` resumes cleanly after sleep/Modern Standby.
        unsafe { wdf::stop_queue_sync(queue) };
    }
    STATUS_SUCCESS
}

unsafe extern "C" fn evt_self_managed_io_cleanup(_device: WDFDEVICE) {
    teardown_io();
}

unsafe extern "C" fn evt_surprise_removal(_device: WDFDEVICE) {
    teardown_io();
}

fn teardown_io() {
    stop_ticker();
    let queue = MANUAL_QUEUE.swap(core::ptr::null_mut(), Ordering::SeqCst);
    if !queue.is_null() {
        // SAFETY: `tick_loop` has joined and `MANUAL_QUEUE` is now null, so no further forwards
        // or retrievals can occur; purge cancels any pended `IOCTL_HID_READ_REPORT` requests.
        unsafe { wdf::purge_queue_sync(queue) };
    }
}

fn tick_loop() {
    // SAFETY: current thread pseudo-handle with standard time-critical priority constant.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    // SAFETY: unnamed high-resolution waitable timer; falls back to sleep if unavailable.
    let timer = unsafe {
        CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))
    }
    .ok();

    let period_ns = TIMER_PERIOD_MS * 1_000_000;
    let start = Instant::now();
    let mut tick_count: u32 = 0;
    let mut next_due_us: u64 = 0;
    let mut n: u64 = 0;

    while !TICKER_STOP.load(Ordering::Acquire) {
        let now_us = elapsed_us();
        if tick_count.is_multiple_of(PUMP_EVERY_N_TICKS) {
            CHANNEL.pump();
        }
        tick_count = tick_count.wrapping_add(1);

        // Flush any output latched before PadShm adoption once the channel is live.
        if CHANNEL.is_adopted() {
            let latched = PENDING_OUTPUT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((len, buf)) = latched {
                CHANNEL.publish_output(&buf[..len]);
            }
        }

        // Flush any rate-limiter coalesced output report at the next window boundary.
        let flushed = OUTPUT_LIMITER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .flush_due(now_us);
        if let Some((len, buf)) = flushed {
            publish_or_latch_output(&buf[..len]);
        }

        // Refresh latched input report under seqlock.
        let kind = current_kind();
        let mut candidate = [0u8; 64];
        if CHANNEL.read_input(&mut candidate) && report_valid_for_kind(kind, &candidate) {
            *INPUT_REPORT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = candidate;
        }

        // Complete at most one pended READ_REPORT on the 4 ms hardware cadence.
        let queue = MANUAL_QUEUE.load(Ordering::Acquire);
        if !queue.is_null()
            && let Some(next) = serve_due(now_us, next_due_us, REPORT_PERIOD_US)
        {
            // SAFETY: `MANUAL_QUEUE` stays live until `stop_ticker` joins us before teardown.
            if let Some(req) = unsafe { wdf::retrieve_next_request(queue) } {
                let mut report = *INPUT_REPORT
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let serial = REPORT_SERIAL.fetch_add(1, Ordering::Relaxed);
                stamp_report_clock(
                    kind,
                    &mut report,
                    serial,
                    now_us,
                    HOST_TIMESTAMP.load(Ordering::Relaxed),
                );
                match req.copy_to_output(&report) {
                    Ok(written) => req.complete_with_info(STATUS_SUCCESS, written),
                    Err(st) => req.complete(st),
                }
                next_due_us = next;
            }
        }

        let now_ns = start.elapsed().as_nanos() as u64;
        n = (n + 1).max(now_ns / period_ns + 1);
        let wait_ns = n * period_ns - now_ns;
        let due_100ns = -((wait_ns / 100).max(1) as i64);
        let armed = timer.is_some_and(|h| {
            // SAFETY: `h` is our owned waitable timer handle alive until loop exit.
            unsafe { SetWaitableTimer(h, &due_100ns, 0, None, None, false) }.is_ok()
        });
        if armed && let Some(h) = timer {
            // SAFETY: `h` is our owned waitable timer handle.
            let _ = unsafe { WaitForSingleObject(h, INFINITE) } == WAIT_OBJECT_0;
        } else {
            std::thread::sleep(Duration::from_nanos(wait_ns));
        }
    }

    if let Some(h) = timer {
        // SAFETY: `h` was created above and is closed once on thread exit.
        let _ = unsafe { CloseHandle(h) };
    }
}

unsafe extern "C" fn evt_io_device_control(
    _queue: WDFQUEUE,
    raw_request: WDFREQUEST,
    output_len: usize,
    _input_len: usize,
    ioctl: ULONG,
) {
    // SAFETY: framework handed us ownership of `raw_request` for this callback invocation.
    let request = unsafe { Request::new(raw_request, output_len) };
    let kind = current_kind();

    match ioctl {
        IOCTL_HID_GET_DEVICE_DESCRIPTOR => {
            let desc = kind.hid_descriptor();
            match request.copy_to_output(&desc) {
                Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
                Err(st) => request.complete(st),
            }
        }
        IOCTL_HID_GET_REPORT_DESCRIPTOR => {
            let rdesc = kind.report_descriptor();
            match request.copy_to_output(rdesc) {
                Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
                Err(st) => request.complete(st),
            }
        }
        IOCTL_HID_GET_DEVICE_ATTRIBUTES => {
            let attrs = kind.hid_attributes();
            match request.copy_to_output(&attrs) {
                Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
                Err(st) => request.complete(st),
            }
        }
        IOCTL_HID_GET_STRING => on_get_string(request, kind),
        IOCTL_HID_READ_REPORT => {
            let manual = MANUAL_QUEUE.load(Ordering::Acquire);
            if manual.is_null() {
                request.complete(STATUS_DEVICE_REMOVED);
                return;
            }
            if let Err((req, st)) = request.forward_to_queue(manual) {
                req.complete(st);
            }
        }
        IOCTL_UMDF_HID_GET_INPUT_REPORT => {
            let mut report = *INPUT_REPORT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            stamp_report_clock(
                kind,
                &mut report,
                REPORT_SERIAL.load(Ordering::Relaxed),
                elapsed_us(),
                HOST_TIMESTAMP.load(Ordering::Relaxed),
            );
            match request.copy_to_output(&report) {
                Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
                Err(st) => request.complete(st),
            }
        }
        IOCTL_HID_WRITE_REPORT | IOCTL_UMDF_HID_SET_OUTPUT_REPORT => {
            on_output_report(request, kind)
        }
        IOCTL_UMDF_HID_SET_FEATURE => on_set_feature(request, kind),
        IOCTL_UMDF_HID_GET_FEATURE => on_get_feature(request, kind),
        _ => request.complete(STATUS_NOT_IMPLEMENTED),
    }
}

fn on_get_string(request: Request, kind: PadKind) {
    let Some(string_id) = wdf::hid_string_id(&request) else {
        request.complete(STATUS_INVALID_PARAMETER);
        return;
    };
    let mut ascii = [0u8; 64];
    let Some(len) = resolve_hid_string(
        kind,
        PAD_INDEX.load(Ordering::Acquire),
        string_id,
        &mut ascii,
    ) else {
        request.complete(STATUS_INVALID_PARAMETER);
        return;
    };
    let mut utf16 = Vec::with_capacity((len + 1) * 2);
    for &b in &ascii[..len] {
        utf16.extend_from_slice(&u16::from(b).to_le_bytes());
    }
    utf16.extend_from_slice(&0u16.to_le_bytes());
    match request.copy_to_output(&utf16) {
        Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
        Err(st) => request.complete(st),
    }
}

fn on_output_report(request: Request, kind: PadKind) {
    let (clamped_len, bytes) = match request.read_clamped_input() {
        Ok(v) => v,
        Err(st) => {
            request.complete(st);
            return;
        }
    };
    if let Some(host_ts) = extract_dualsense_host_timestamp(kind, &bytes[..clamped_len]) {
        HOST_TIMESTAMP.store(host_ts, Ordering::Relaxed);
    }
    let admit = OUTPUT_LIMITER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .admit(elapsed_us(), &bytes[..clamped_len]);
    if let OutputAdmit::PublishNow { len, report } = admit {
        publish_or_latch_output(&report[..len]);
    }
    request.complete_with_info(STATUS_SUCCESS, clamped_len);
}

fn on_set_feature(request: Request, kind: PadKind) {
    let (clamped_len, bytes) = match request.read_clamped_feature_input() {
        Ok(v) => v,
        Err(st) => {
            request.complete(st);
            return;
        }
    };
    let slice = &bytes[..clamped_len];
    let is_adopted = CHANNEL.is_adopted();
    let boot_challenge = if is_adopted {
        None
    } else {
        CHANNEL.read_challenge()
    };

    let file_key = request.file_object_key();
    let action = FEATURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .on_set_feature(file_key, is_adopted, boot_challenge, kind, slice);
    match action {
        SetFeatureAction::Ack { written } | SetFeatureAction::ArmedProof { written } => {
            request.complete_with_info(STATUS_SUCCESS, written);
        }
        SetFeatureAction::DeniedProof => {
            request.complete(STATUS_ACCESS_DENIED);
        }
        SetFeatureAction::Refused => {
            request.complete(STATUS_INVALID_DEVICE_REQUEST);
        }
        SetFeatureAction::ForwardToHost {
            written,
            len,
            report,
        } => {
            let admit = OUTPUT_LIMITER
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .admit(elapsed_us(), &report[..len]);
            if let OutputAdmit::PublishNow {
                len: plen,
                report: pbuf,
            } = admit
            {
                publish_or_latch_output(&pbuf[..plen]);
            }
            request.complete_with_info(STATUS_SUCCESS, written);
        }
    }
}

fn on_get_feature(request: Request, kind: PadKind) {
    let report_id = match request.read_input_first_byte() {
        Some(id) => id,
        None if kind == PadKind::SteamDeck => 0,
        None => {
            request.complete(STATUS_INVALID_PARAMETER);
            return;
        }
    };
    let is_adopted = CHANNEL.is_adopted();
    let pad_index = PAD_INDEX.load(Ordering::Acquire);

    let file_key = request.file_object_key();
    let action = FEATURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .on_get_feature(
            file_key,
            is_adopted,
            kind,
            report_id,
            pad_index,
            std::process::id(),
        );
    match action {
        GetFeatureAction::Reply { len, reply } => {
            let out_cap = request.output_len();
            let send_len = if !is_adopted
                && kind.is_dualsense_family()
                && report_id == HID_FEATURE_REPORT_CHANNEL_PROOF
                && out_cap > 0
            {
                if out_cap < 17 {
                    request.complete(STATUS_BUFFER_TOO_SMALL);
                    return;
                }
                len.min(out_cap)
            } else {
                len
            };
            match request.copy_to_output(&reply[..send_len]) {
                Ok(n) => request.complete_with_info(STATUS_SUCCESS, n),
                Err(st) => request.complete(st),
            }
        }
        GetFeatureAction::AccessDenied => request.complete(STATUS_ACCESS_DENIED),
        GetFeatureAction::NotImplemented => request.complete(STATUS_NOT_IMPLEMENTED),
    }
}
