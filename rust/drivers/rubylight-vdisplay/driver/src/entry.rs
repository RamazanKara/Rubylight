//! `DriverEntry` and device add: the IddCx client config, the device, the control interface.
//!
//! From punktfunk's pf-vdisplay `entry.rs` by Enrico Bühler (unom), MIT OR Apache-2.0.

use std::sync::atomic::{AtomicBool, Ordering};

use wdk_iddcx::nt_success;
use wdk_sys::{
    GUID, NTSTATUS, PCUNICODE_STRING, PDRIVER_OBJECT, PWDFDEVICE_INIT, ULONG, WDF_DRIVER_CONFIG,
    WDF_NO_HANDLE, WDF_NO_OBJECT_ATTRIBUTES, WDF_PNPPOWER_EVENT_CALLBACKS, WDFDEVICE, WDFDRIVER,
    call_unsafe_wdf_function_binding, iddcx,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetProcessInformation,
};

use crate::callbacks;

/// `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION` (Windows 11): keep our own timer
/// resolution even while `WUDFHost.exe` has no foreground window.
const PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

/// True when the OS reports IddCx 1.11 D3D12 swap-chain support (checked once in `DriverEntry`).
static D3D12_SUPPORTED: AtomicBool = AtomicBool::new(false);
/// True when `RLVD_FORCE_D3D11` is enabled (unconditionally keeps every monitor on D3D11).
static FORCE_D3D11: AtomicBool = AtomicBool::new(false);
/// True when `RLVD_FORCE_D3D12` is enabled (opts every monitor into D3D12 when supported and
/// not overridden by `RLVD_FORCE_D3D11`).
static FORCE_D3D12: AtomicBool = AtomicBool::new(false);

fn knob_enabled(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

fn select_d3d12(os_supported: bool, force_d3d11: bool, force_d3d12: bool, requested: bool) -> bool {
    os_supported && !force_d3d11 && (requested || force_d3d12)
}

/// Whether this driver instance can accept opt-in IddCx 1.11 D3D12 swap chains
/// (`CAP_D3D12_SWAP_CHAIN`).
pub fn d3d12_available() -> bool {
    D3D12_SUPPORTED.load(Ordering::Acquire) && !FORCE_D3D11.load(Ordering::Acquire)
}

/// Whether every monitor is forced onto the IddCx 1.11 D3D12 swap chain via
/// `RLVD_FORCE_D3D12`.
pub fn force_d3d12() -> bool {
    d3d12_available() && FORCE_D3D12.load(Ordering::Acquire)
}

/// Whether a monitor whose `IOCTL_ADD` set `ADD_FLAG_D3D12` (`requested`) should run on the
/// IddCx 1.11 D3D12 swap chain (`true`) or the default IddCx 1.10 D3D11 swap
/// chain (`false`).
pub fn resolve_d3d12(requested: bool) -> bool {
    select_d3d12(
        D3D12_SUPPORTED.load(Ordering::Acquire),
        FORCE_D3D11.load(Ordering::Acquire),
        FORCE_D3D12.load(Ordering::Acquire),
        requested,
    )
}

/// Opt `WUDFHost.exe` out of EcoQoS efficiency-core throttling and background timer coalescing.
fn opt_out_ecoqos() {
    let apply = |mask: u32| -> windows::core::Result<()> {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: mask,
            StateMask: 0,
        };
        // SAFETY: `GetCurrentProcess()` is a valid pseudo-handle and `state` matches the
        // `ProcessPowerThrottling` contract with exact byte size.
        unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast(),
                core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        }
    };
    let full =
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    if let Err(e) = apply(full) {
        if let Err(e2) = apply(PROCESS_POWER_THROTTLING_EXECUTION_SPEED) {
            dbglog!("[rlvd] EcoQoS opt-out failed ({e:?}; fallback {e2:?})");
        } else {
            dbglog!("[rlvd] EcoQoS opt-out active (execution speed)");
        }
    } else {
        dbglog!("[rlvd] EcoQoS opt-out active (execution speed + timer resolution)");
    }
}

#[unsafe(export_name = "DriverEntry")]
pub unsafe extern "system" fn driver_entry(
    driver: PDRIVER_OBJECT,
    registry_path: PCUNICODE_STRING,
) -> NTSTATUS {
    dbglog!(
        "[rlvd] DriverEntry (driver {}, protocol {})",
        env!("CARGO_PKG_VERSION"),
        rubylight_vdisplay_proto::PROTOCOL_VERSION
    );
    opt_out_ecoqos();
    let mut config = WDF_DRIVER_CONFIG {
        Size: core::mem::size_of::<WDF_DRIVER_CONFIG>() as ULONG,
        EvtDriverDeviceAdd: Some(driver_add),
        ..Default::default()
    };
    // SAFETY: `driver` and `registry_path` come from the loader; `config` is valid.
    let st = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDriverCreate,
            driver,
            registry_path,
            WDF_NO_OBJECT_ATTRIBUTES,
            &mut config,
            WDF_NO_HANDLE.cast::<WDFDRIVER>()
        )
    };
    dbglog!("[rlvd] WdfDriverCreate -> {st:#x}");
    if nt_success(st) {
        let (supported, force_d3d11, force_d3d12) = probe_d3d12_swap_chain();
        D3D12_SUPPORTED.store(supported, Ordering::Release);
        FORCE_D3D11.store(force_d3d11, Ordering::Release);
        FORCE_D3D12.store(force_d3d12, Ordering::Release);
    }
    st
}

extern "C" fn driver_add(_driver: WDFDRIVER, mut init: PWDFDEVICE_INIT) -> NTSTATUS {
    dbglog!("[rlvd] driver_add");
    // The adapter is created on the first D0 entry.
    let mut pnp = WDF_PNPPOWER_EVENT_CALLBACKS {
        Size: core::mem::size_of::<WDF_PNPPOWER_EVENT_CALLBACKS>() as ULONG,
        EvtDeviceD0Entry: Some(callbacks::device_d0_entry),
        EvtDeviceD0Exit: Some(callbacks::device_d0_exit),
        EvtDeviceReleaseHardware: Some(callbacks::device_release_hardware),
        ..Default::default()
    };
    // SAFETY: `init` is the framework's device-init; `pnp` is valid for the call.
    unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceInitSetPnpPowerEventCallbacks, init, &mut pnp);
    }

    // A control handle's close is the owner-gone signal, so a crashed host's monitors depart
    // at once instead of after the watchdog window.
    let mut files = wdk_sys::WDF_FILEOBJECT_CONFIG {
        Size: core::mem::size_of::<wdk_sys::WDF_FILEOBJECT_CONFIG>() as ULONG,
        EvtFileCleanup: Some(crate::watchdog::evt_file_cleanup),
        AutoForwardCleanupClose: wdk_sys::_WDF_TRI_STATE::WdfUseDefault,
        FileObjectClass: wdk_sys::_WDF_FILEOBJECT_CLASS::WdfFileObjectWdfCannotUseFsContexts,
        ..Default::default()
    };
    // SAFETY: `init` is the framework's device-init; `files` is valid for the call.
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceInitSetFileObjectConfig,
            init,
            &mut files,
            WDF_NO_OBJECT_ATTRIBUTES
        );
    }

    // Match the running IddCx framework's `IDD_CX_CLIENT_CONFIG` size: IddCx 1.11 added
    // `EvtIddCxMonitorI2CTransmitAndReceive` at the end, so on an IddCx 1.10 OS (Windows 11
    // 23H2) pass the exact 1.10 prefix size so `IddCxDeviceInitConfig` succeeds cleanly.
    // SAFETY: IddCx loaded this driver.
    let cfg_size = if unsafe { wdk_iddcx::client_newer_than_framework() } {
        core::mem::offset_of!(
            iddcx::IDD_CX_CLIENT_CONFIG,
            EvtIddCxMonitorI2CTransmitAndReceive
        ) as u32
    } else {
        core::mem::size_of::<iddcx::IDD_CX_CLIENT_CONFIG>() as u32
    };
    let cfg = iddcx::IDD_CX_CLIENT_CONFIG {
        Size: cfg_size,
        EvtIddCxAdapterInitFinished: Some(callbacks::adapter_init_finished),
        EvtIddCxParseMonitorDescription: Some(callbacks::parse_monitor_description),
        EvtIddCxMonitorGetDefaultDescriptionModes: Some(callbacks::monitor_get_default_modes),
        EvtIddCxMonitorQueryTargetModes: Some(callbacks::monitor_query_modes),
        EvtIddCxAdapterCommitModes: Some(callbacks::adapter_commit_modes),
        // The `*2` mode DDIs and the HDR callbacks, obligated by CAN_PROCESS_FP16. The OS
        // prefers them on IddCx 1.10 and falls back to the v1 set down-level.
        EvtIddCxParseMonitorDescription2: Some(callbacks::parse_monitor_description2),
        EvtIddCxMonitorQueryTargetModes2: Some(callbacks::monitor_query_modes2),
        EvtIddCxAdapterCommitModes2: Some(callbacks::adapter_commit_modes2),
        EvtIddCxAdapterQueryTargetInfo: Some(callbacks::query_target_info),
        EvtIddCxMonitorSetDefaultHdrMetaData: Some(callbacks::set_default_hdr_metadata),
        EvtIddCxMonitorSetGammaRamp: Some(callbacks::set_gamma_ramp),
        EvtIddCxMonitorAssignSwapChain: Some(callbacks::assign_swap_chain),
        EvtIddCxMonitorUnassignSwapChain: Some(callbacks::unassign_swap_chain),
        EvtIddCxDeviceIoControl: Some(callbacks::device_io_control),
        ..Default::default()
    };
    // SAFETY: `init` is the framework's device-init; `cfg` is fully populated and sized.
    let status = unsafe { wdk_iddcx::IddCxDeviceInitConfig(init, &cfg) };
    dbglog!("[rlvd] IddCxDeviceInitConfig -> {status:#x}");
    if !nt_success(status) {
        return status;
    }

    let mut device: WDFDEVICE = core::ptr::null_mut();
    // The cleanup callback stops every monitor's swap-chain worker on device removal.
    let mut dev_attr = wdk_sys::WDF_OBJECT_ATTRIBUTES {
        Size: core::mem::size_of::<wdk_sys::WDF_OBJECT_ATTRIBUTES>() as u32,
        ExecutionLevel: wdk_sys::_WDF_EXECUTION_LEVEL::WdfExecutionLevelInheritFromParent,
        SynchronizationScope:
            wdk_sys::_WDF_SYNCHRONIZATION_SCOPE::WdfSynchronizationScopeInheritFromParent,
        EvtCleanupCallback: Some(callbacks::device_cleanup),
        ..Default::default()
    };
    // SAFETY: `init` was configured above; `dev_attr` is a valid attributes block.
    let status = unsafe {
        call_unsafe_wdf_function_binding!(WdfDeviceCreate, &mut init, &mut dev_attr, &mut device)
    };
    dbglog!("[rlvd] WdfDeviceCreate -> {status:#x}");
    if !nt_success(status) {
        return status;
    }

    // SAFETY: `device` is the just-created WDFDEVICE.
    let status = unsafe { wdk_iddcx::IddCxDeviceInitialize(device) };
    dbglog!("[rlvd] IddCxDeviceInitialize -> {status:#x}");
    if !nt_success(status) {
        return status;
    }

    // The watchdog timer exists before the interface does, so no IOCTL beats it.
    let status = crate::watchdog::create(device);
    if !nt_success(status) {
        return status;
    }

    // Rubylight's own control interface: the host opens this GUID and sends the
    // rubylight-vdisplay-proto IOCTLs, which arrive in EvtIddCxDeviceIoControl.
    let (d1, d2, d3, d4) = rubylight_vdisplay_proto::interface_guid_fields();
    let guid = GUID {
        Data1: d1,
        Data2: d2,
        Data3: d3,
        Data4: d4,
    };
    // SAFETY: `device` is the just-created WDFDEVICE; `guid` lives for the call.
    let status = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceCreateDeviceInterface,
            device,
            &guid,
            core::ptr::null()
        )
    };
    dbglog!("[rlvd] WdfDeviceCreateDeviceInterface -> {status:#x}");
    status
}

/// Log the IddCx framework version and probe IddCx 1.11 D3D12 swap-chain support
/// (`IddCxCheckOsFeatureSupport` + `IddCxSwapChainSetDevice2`). Monitors default to IddCx 1.10
/// D3D11 and opt into D3D12 per monitor via `ADD_FLAG_D3D12` (or globally via
/// `RLVD_FORCE_D3D12=1`), while `RLVD_FORCE_D3D11=1` unconditionally forces D3D11.
fn probe_d3d12_swap_chain() -> (bool, bool, bool) {
    let mut version = iddcx::IDARG_OUT_GETVERSION::default();
    // SAFETY: IddCx loaded the driver; `version` is a valid out block.
    let status = unsafe { wdk_iddcx::IddCxGetVersion(&mut version) };
    // The DDI count is only set when the driver is newer than the framework.
    // SAFETY: as above.
    let count = if unsafe { wdk_iddcx::client_newer_than_framework() } {
        // SAFETY: as above.
        format!(", {} DDIs", unsafe { wdk_iddcx::function_count() })
    } else {
        String::new()
    };
    let check_idx = iddcx::_IDDFUNCENUM::IddCxCheckOsFeatureSupportTableIndex;
    let set2_idx = iddcx::_IDDFUNCENUM::IddCxSwapChainSetDevice2TableIndex;
    // SAFETY: IddCx loaded the driver; no adapter exists yet.
    let ddis_ok = unsafe { wdk_iddcx::available(check_idx) && wdk_iddcx::available(set2_idx) };
    let (reported, d3d12_desc) = if ddis_ok {
        let mut features = iddcx::IDARG_OUT_FEATURES_SUPPORTED {
            Size: core::mem::size_of::<iddcx::IDARG_OUT_FEATURES_SUPPORTED>() as ULONG,
            ..Default::default()
        };
        // SAFETY: `IddCxCheckOsFeatureSupport` is populated (checked above) and no adapter exists.
        let st = unsafe { wdk_iddcx::IddCxCheckOsFeatureSupport(&mut features) };
        let flag = iddcx::IDDCX_DEVICE_FEATURES_1_11::IDDCX_DEVICE_FEATURES_1_11_D3D12;
        if !nt_success(st) {
            (
                false,
                format!("unknown: IddCxCheckOsFeatureSupport -> {st:#x}"),
            )
        } else if features.Features_1_11 & flag != 0 {
            (true, "reported".into())
        } else {
            (false, "not reported".into())
        }
    } else {
        (
            false,
            "unavailable: framework predates IddCx 1.11 (using D3D11 fallback)".into(),
        )
    };
    let force_d3d11 = knob_enabled(crate::log::knob("RLVD_FORCE_D3D11").as_deref());
    let force_d3d12 = knob_enabled(crate::log::knob("RLVD_FORCE_D3D12").as_deref());
    dbglog!(
        "[rlvd] IddCx framework version {:#x} (IddCxGetVersion -> {status:#x}{count}); D3D12 swap chain: {d3d12_desc}; mode: {}",
        version.IddCxVersion,
        if force_d3d11 {
            "D3D11 (forced via RLVD_FORCE_D3D11)"
        } else if reported && force_d3d12 {
            "D3D12 (forced via RLVD_FORCE_D3D12)"
        } else if reported {
            "D3D11 default (IddCx 1.11 D3D12 available on request)"
        } else {
            "D3D11 fallback (IddCx 1.10)"
        }
    );
    (reported, force_d3d11, force_d3d12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d3d12_defaults_off_and_honors_opt_in_and_force_knobs() {
        assert!(!select_d3d12(true, false, false, false));
        assert!(select_d3d12(true, false, false, true));
        assert!(select_d3d12(true, false, true, false));
        assert!(!select_d3d12(true, true, true, true));
        assert!(!select_d3d12(false, false, true, true));

        assert!(!knob_enabled(None));
        assert!(!knob_enabled(Some("")));
        assert!(!knob_enabled(Some("0")));
        assert!(!knob_enabled(Some("false")));
        assert!(!knob_enabled(Some("OFF")));
        assert!(knob_enabled(Some("1")));
        assert!(knob_enabled(Some("true")));
    }
}
