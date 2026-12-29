//! The functions a game calls, with the arguments of the XInput library of Windows. The build
//! script gives each its name and number there: the names here are only for the linker.
//! Nothing here may panic: the release build would end the game.

use crate::shape::{
    ANY_PLAYER, BATTERY_OF_HEADSET, BATTERY_OF_PAD, BatteryInformation, CapabilitiesEx, EMPTY,
    FLAG_GAMEPAD, Keystroke, State, Vibration, XinputCapabilities, battery, capabilities,
    capabilities_ex, gamepad,
};
use butterpollo_own_pad::{BAD_ARGUMENTS, DEVICE_NOT_CONNECTED, Pads, SLOTS, Windows, stay_loaded};
use std::{
    sync::{LazyLock, Mutex, PoisonError},
    time::Instant,
};

const SUCCESS: u32 = 0;

/// A game may call from any thread. From its first call on the library stays loaded, so the
/// pads it holds open are never left behind by a game that frees it.
static PADS: LazyLock<Mutex<Pads<Windows>>> = LazyLock::new(|| {
    stay_loaded((&raw const HERE).cast());
    Mutex::new(Pads::new(Windows))
});
/// Something that lies in this library.
static HERE: u8 = 0;

fn pads<T>(ask: impl FnOnce(&mut Pads<Windows>, Instant) -> T) -> T {
    let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    ask(&mut pads, Instant::now())
}

fn code(answer: Result<(), u32>) -> u32 {
    answer.err().unwrap_or(SUCCESS)
}

/// # Safety
/// `state` is null or valid for a write of one [`State`].
unsafe fn state(player: u32, state: *mut State, guide: bool) -> u32 {
    if state.is_null() {
        return BAD_ARGUMENTS;
    }
    code(pads(|pads, now| {
        let (packet, pad) = pads.state(player, now)?;
        let answer = State {
            packet,
            gamepad: gamepad(pad, guide),
        };
        // SAFETY: not null, and the caller made it valid for this write.
        unsafe { state.write_unaligned(answer) };
        Ok(())
    }))
}

/// `XInputGetState`.
///
/// # Safety
/// `state` is null or valid for a write of one `XINPUT_STATE`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_state(player: u32, state: *mut State) -> u32 {
    // SAFETY: the caller's contract is this function's.
    unsafe { self::state(player, state, false) }
}

/// The function behind number 100: the state with the Guide button.
///
/// # Safety
/// `state` is null or valid for a write of one `XINPUT_STATE`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_state_ex(player: u32, state: *mut State) -> u32 {
    // SAFETY: the caller's contract is this function's.
    unsafe { self::state(player, state, true) }
}

/// `XInputSetState`.
///
/// # Safety
/// `vibration` is null or valid for a read of one `XINPUT_VIBRATION`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_set_state(player: u32, vibration: *const Vibration) -> u32 {
    if vibration.is_null() {
        return BAD_ARGUMENTS;
    }
    // SAFETY: not null, and the caller made it valid for this read.
    let Vibration { left, right } = unsafe { vibration.read_unaligned() };
    code(pads(|pads, now| pads.rumble(player, left, right, now)))
}

/// `XInputGetCapabilities`.
///
/// # Safety
/// `out` is null or valid for a write of one `XINPUT_CAPABILITIES`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_capabilities(
    player: u32,
    flags: u32,
    out: *mut XinputCapabilities,
) -> u32 {
    if out.is_null() || flags & !FLAG_GAMEPAD != 0 {
        return BAD_ARGUMENTS;
    }
    code(pads(|pads, now| {
        let answer = capabilities(pads.capabilities(player, now)?);
        // SAFETY: not null, and the caller made it valid for this write.
        unsafe { out.write_unaligned(answer) };
        Ok(())
    }))
}

/// The function behind number 108: the capabilities with the pad's USB model.
///
/// # Safety
/// `out` is null or valid for a write of one [`CapabilitiesEx`].
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_capabilities_ex(
    _reserved: u32,
    player: u32,
    flags: u32,
    out: *mut CapabilitiesEx,
) -> u32 {
    if out.is_null() || flags & !FLAG_GAMEPAD != 0 {
        return BAD_ARGUMENTS;
    }
    code(pads(|pads, now| {
        let answer = capabilities_ex(pads.capabilities(player, now)?);
        // SAFETY: not null, and the caller made it valid for this write.
        unsafe { out.write_unaligned(answer) };
        Ok(())
    }))
}

/// `XInputEnable`.
#[unsafe(no_mangle)]
pub extern "system" fn own_pad_enable(enable: i32) {
    pads(|pads, _| pads.enable(enable != 0));
}

/// `XInputGetBatteryInformation`.
///
/// # Safety
/// `out` is null or valid for a write of one `XINPUT_BATTERY_INFORMATION`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_battery_information(
    player: u32,
    device: u32,
    out: *mut BatteryInformation,
) -> u32 {
    // The argument is one byte, and Windows promises nothing about the rest of its register.
    let device = device.to_le_bytes()[0];
    if out.is_null() || !matches!(device, BATTERY_OF_PAD | BATTERY_OF_HEADSET) {
        return BAD_ARGUMENTS;
    }
    code(pads(|pads, now| {
        let answer = battery(pads.battery(player, device == BATTERY_OF_HEADSET, now)?);
        // SAFETY: not null, and the caller made it valid for this write.
        unsafe { out.write_unaligned(answer) };
        Ok(())
    }))
}

/// `XInputGetKeystroke`: no key, as with a pad nobody touches. Games read the state.
///
/// # Safety
/// Nothing is read or written through `_keystroke`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_keystroke(
    player: u32,
    _reserved: u32,
    _keystroke: *mut Keystroke,
) -> u32 {
    pads(|pads, now| {
        let players = if player == ANY_PLAYER {
            0..SLOTS
        } else {
            player..player.saturating_add(1)
        };
        let mut answer = DEVICE_NOT_CONNECTED;
        for player in players {
            match pads.connected(player, now) {
                Ok(()) => return EMPTY,
                Err(BAD_ARGUMENTS) => answer = BAD_ARGUMENTS,
                Err(_) => {}
            }
        }
        answer
    })
}

/// `XInputGetAudioDeviceIds`. A pad has no headset: both names are empty.
///
/// # Safety
/// Each count is null or valid for a read and a write of one `UINT`, and each name is null or
/// valid for a write of as many characters as its count says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_audio_device_ids(
    player: u32,
    render: *mut u16,
    render_count: *mut u32,
    capture: *mut u16,
    capture_count: *mut u32,
) -> u32 {
    let connected = pads(|pads, now| pads.connected(player, now));
    if connected.is_ok() {
        for (name, count) in [(render, render_count), (capture, capture_count)] {
            if count.is_null() {
                continue;
            }
            // SAFETY: not null, and the caller made the count valid for this read and write
            // and the name for a write of that many characters.
            unsafe {
                let room = !name.is_null() && count.read_unaligned() > 0;
                if room {
                    name.write_unaligned(0);
                }
                count.write_unaligned(room.into());
            }
        }
    }
    code(connected)
}

/// `XInputGetDSoundAudioDeviceGuids`: the same for XInput 1.3, which names the headset's sound
/// devices by GUID.
///
/// # Safety
/// `render` and `capture` are null or valid for a write of one `GUID` each.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn own_pad_get_dsound_audio_device_guids(
    player: u32,
    render: *mut [u8; 16],
    capture: *mut [u8; 16],
) -> u32 {
    let connected = pads(|pads, now| pads.connected(player, now));
    if connected.is_ok() {
        for guid in [render, capture] {
            if !guid.is_null() {
                // SAFETY: not null, and the caller made it valid for this write.
                unsafe { guid.write_unaligned([0; 16]) };
            }
        }
    }
    code(connected)
}

/// The function behind number 103. A pad on a cable has no power switch.
#[unsafe(no_mangle)]
pub extern "system" fn own_pad_power_off_controller(player: u32) -> u32 {
    code(pads(|pads, now| pads.connected(player, now)))
}

/// The functions behind numbers 101, 102 and 104 wait for the Guide button, end that wait and
/// name the pad's USB port. A pad of Rubylight's driver offers none of the three, and no
/// argument is touched.
fn not_offered(player: u32) -> u32 {
    /// `ERROR_NOT_SUPPORTED`.
    const NOT_SUPPORTED: u32 = 50;
    pads(|pads, now| pads.connected(player, now)).map_or_else(|error| error, |()| NOT_SUPPORTED)
}

/// The function behind number 101.
#[unsafe(no_mangle)]
pub extern "system" fn own_pad_wait_for_guide_button(player: u32) -> u32 {
    not_offered(player)
}

/// The function behind number 102.
#[unsafe(no_mangle)]
pub extern "system" fn own_pad_cancel_guide_button_wait(player: u32) -> u32 {
    not_offered(player)
}

/// The function behind number 104.
#[unsafe(no_mangle)]
pub extern "system" fn own_pad_get_base_bus_information(player: u32) -> u32 {
    not_offered(player)
}
