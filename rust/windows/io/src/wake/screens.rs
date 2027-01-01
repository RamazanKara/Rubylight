//! Whether Windows has switched the PC's screens off.
use std::{
    ffi::c_void,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};
use windows::Win32::{
    Foundation::HANDLE,
    System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING,
        PowerSettingRegisterNotification,
    },
    UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE},
};
use windows::core::GUID;

/// `GUID_CONSOLE_DISPLAY_STATE`: the PC's own screens, in any session.
const SCREENS: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

/// Windows' value: 0 is off, 1 on and 2 dimmed.
static STATE: AtomicU32 = AtomicU32::new(UNKNOWN);
const UNKNOWN: u32 = u32::MAX;

unsafe extern "system" fn changed(
    _context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        // SAFETY: with this event Windows passes a setting that lives as long as the call, and
        // the value is read only if it is as long as a DWORD.
        unsafe {
            let setting = setting.cast::<POWERBROADCAST_SETTING>();
            if (*setting).PowerSetting == SCREENS
                && (*setting).DataLength as usize >= size_of::<u32>()
            {
                let state = (&raw const (*setting).Data).cast::<u32>().read_unaligned();
                STATE.store(state, Ordering::Release);
            }
        }
    }
    0
}

/// Whether the PC's screens are off, by Windows' own news, which the host hears from the first
/// call on until it ends. Until the first news, or if Windows refuses it, they count as on.
pub fn screens_off() -> bool {
    static HEARD: OnceLock<()> = OnceLock::new();
    HEARD.get_or_init(|| {
        let to = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(changed),
            Context: std::ptr::null_mut(),
        };
        let mut registration = std::ptr::null_mut();
        // SAFETY: Windows copies the parameters. The callback is a function without a context,
        // so it may be called for as long as the process runs.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &SCREENS,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw const to).cast_mut().cast()),
                &mut registration,
            )
        };
        if let Err(error) = result.ok() {
            tracing::warn!(%error, "Windows doesn't tell whether the PC's screens are off");
        }
    });
    STATE.load(Ordering::Acquire) == 0
}
