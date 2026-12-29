//! The structures of `XInput.h`, and a pad's answers in them.

use butterpollo_own_pad::{Battery, Capabilities, GUIDE, PadState};

/// `ERROR_EMPTY`: `XInputGetKeystroke` has no key to report.
pub const EMPTY: u32 = 4306;
/// `XINPUT_FLAG_GAMEPAD`, the only flag `XInputGetCapabilities` knows.
pub const FLAG_GAMEPAD: u32 = 1;
/// `XUSER_INDEX_ANY` of `XInputGetKeystroke`.
pub const ANY_PLAYER: u32 = 0xFF;
/// `BATTERY_DEVTYPE_GAMEPAD` and `BATTERY_DEVTYPE_HEADSET`.
pub const BATTERY_OF_PAD: u8 = 0;
pub const BATTERY_OF_HEADSET: u8 = 1;

/// `XINPUT_GAMEPAD`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gamepad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

/// `XINPUT_STATE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub packet: u32,
    pub gamepad: Gamepad,
}

/// `XINPUT_VIBRATION`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vibration {
    pub left: u16,
    pub right: u16,
}

/// `XINPUT_CAPABILITIES`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XinputCapabilities {
    pub kind: u8,
    pub subtype: u8,
    pub flags: u16,
    pub gamepad: Gamepad,
    pub vibration: Vibration,
}

/// What the function behind number 108 fills in: the capabilities and the pad's USB model.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapabilitiesEx {
    pub capabilities: XinputCapabilities,
    pub vendor: u16,
    pub product: u16,
    pub revision: u16,
    pub reserved: u16,
    pub reserved_2: u32,
}

/// `XINPUT_BATTERY_INFORMATION`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatteryInformation {
    pub kind: u8,
    pub level: u8,
}

/// `XINPUT_KEYSTROKE`. Only its size matters here: no key is ever reported.
#[repr(C)]
pub struct Keystroke {
    pub virtual_key: u16,
    pub unicode: u16,
    pub flags: u16,
    pub player: u8,
    pub hid_code: u8,
}

/// The pad as `XInputGetState` shows it. Guide is a button only the function behind number 100
/// reports.
pub fn gamepad(pad: PadState, guide: bool) -> Gamepad {
    Gamepad {
        buttons: if guide {
            pad.buttons
        } else {
            pad.buttons & !GUIDE
        },
        left_trigger: pad.left_trigger,
        right_trigger: pad.right_trigger,
        thumb_lx: pad.left_x,
        thumb_ly: pad.left_y,
        thumb_rx: pad.right_x,
        thumb_ry: pad.right_y,
    }
}

pub fn capabilities(pad: Capabilities) -> XinputCapabilities {
    XinputCapabilities {
        kind: pad.kind,
        subtype: pad.subtype,
        flags: pad.flags,
        gamepad: gamepad(pad.pad, false),
        vibration: Vibration {
            left: pad.motors[0].into(),
            right: pad.motors[1].into(),
        },
    }
}

pub fn capabilities_ex(pad: Capabilities) -> CapabilitiesEx {
    CapabilitiesEx {
        capabilities: capabilities(pad),
        vendor: pad.vendor,
        product: pad.product,
        revision: pad.revision,
        ..Default::default()
    }
}

pub fn battery(battery: Battery) -> BatteryInformation {
    BatteryInformation {
        kind: battery.kind,
        level: battery.level,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_the_sizes_of_xinput_h() {
        assert_eq!(size_of::<Gamepad>(), 12);
        assert_eq!(size_of::<State>(), 16);
        assert_eq!(size_of::<Vibration>(), 4);
        assert_eq!(size_of::<XinputCapabilities>(), 20);
        assert_eq!(size_of::<CapabilitiesEx>(), 32);
        assert_eq!(size_of::<BatteryInformation>(), 2);
        assert_eq!(size_of::<Keystroke>(), 8);
    }

    #[test]
    fn guide_is_a_button_only_for_the_function_without_a_name() {
        let pad = PadState {
            buttons: 0x1000 | GUIDE,
            left_trigger: 1,
            right_trigger: 2,
            left_x: 3,
            left_y: -4,
            right_x: 5,
            right_y: -6,
        };
        let seen = gamepad(pad, false);
        assert_eq!(seen.buttons, 0x1000);
        assert_eq!(
            (seen.left_trigger, seen.right_trigger),
            (pad.left_trigger, pad.right_trigger)
        );
        assert_eq!(
            [seen.thumb_lx, seen.thumb_ly, seen.thumb_rx, seen.thumb_ry],
            [3, -4, 5, -6]
        );
        assert_eq!(gamepad(pad, true).buttons, 0x1000 | GUIDE);
    }

    #[test]
    fn a_pads_capabilities_are_those_of_a_wired_xbox_360_pad() {
        let pad = Capabilities {
            kind: 1,
            subtype: 1,
            flags: 0x000C,
            pad: PadState {
                buttons: 0xF7FF,
                left_trigger: 255,
                right_trigger: 255,
                left_x: -64,
                left_y: -64,
                right_x: -64,
                right_y: -64,
            },
            motors: [255, 255],
            vendor: 0x045E,
            product: 0x028E,
            revision: 0x0110,
        };
        let seen = capabilities_ex(pad);
        assert_eq!(seen.capabilities.gamepad.buttons, 0xF3FF);
        assert_eq!(
            seen.capabilities.vibration,
            Vibration {
                left: 255,
                right: 255
            }
        );
        assert_eq!(
            (seen.vendor, seen.product, seen.revision),
            (0x045E, 0x028E, 0x0110)
        );
        assert_eq!((seen.reserved, seen.reserved_2), (0, 0));
    }
}
