//! Whether Windows has switched the PC's screens off.
use std::{
    ffi::c_void,
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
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
static WENT_OFF: AtomicU64 = AtomicU64::new(0);

fn news(state: u32) {
    if state == 0 && STATE.load(Ordering::Acquire) != 0 {
        WENT_OFF.fetch_add(1, Ordering::AcqRel);
    }
    STATE.store(state, Ordering::Release);
}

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
                news(state);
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
        // Windows doesn't say that it copies them, so they stay for as long as the host runs.
        let to = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(changed),
            Context: std::ptr::null_mut(),
        }));
        let mut registration = std::ptr::null_mut();
        // SAFETY: the parameters are never freed. The callback is a function without a context,
        // so it may be called for as long as the process runs.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &SCREENS,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw mut *to).cast()),
                &mut registration,
            )
        };
        if let Err(error) = result.ok() {
            tracing::warn!(%error, "Windows doesn't tell whether the PC's screens are off");
        }
    });
    STATE.load(Ordering::Acquire) == 0
}

/// How often the PC's screens went off since the host first asked. Whoever keeps the last number
/// notices a time off too short to be seen in [`screens_off`].
pub fn screens_went_off() -> u64 {
    WENT_OFF.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_time_off_is_counted_once() {
        let before = screens_went_off();
        for state in [1, 0, 0, 1, 2, 0, 1] {
            news(state);
        }
        assert_eq!(screens_went_off(), before + 2);
    }
}
