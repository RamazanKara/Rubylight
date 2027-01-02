// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT
//
// Wire layouts, DualSense Edge descriptor, Steam Deck feature replies, and sealed-channel
// concepts adapted from Punktfunk (https://git.unom.io/unom/punktfunk, Copyright (c) 2026
// unom - Enrico Bühler, MIT OR Apache-2.0) and Rubylight's Nonary/libvirtualgamepad DualSense
// port (Copyright (c) 2026 Chase Payne, MIT).
// Rubylight security hardening (random per-devnode mailbox suffix via DEVPROPERTY, read-only
// LocalService mailbox, host challenge-response ChannelProof without impersonation/file-object
// dependencies, LocalSystem owner + SY-only DACL section verification, one-shot adoption,
// suspend/restart and surprise-removal teardown, clamped lengths, and bounded output rate)
// added on 2027-01-02.

//! Portable protocol, HID descriptors, and security state machines for `rubylight_vhid`,
//! Rubylight's user-mode UMDF2 `mshidumdf` virtual HID minidriver.
//!
//! Version 1 supports exactly three native identities:
//! - DualSense (`054C:0CE6`, wired USB HID identity)
//! - DualSense Edge (`054C:0DF2`, wired USB HID identity + native back/Fn paddles)
//! - Steam Deck (`28DE:1205`, wired Valve HID identity)

use core::mem::{offset_of, size_of};

use crate::profiles::dualsense as ds5_profile;

/// Bootstrap mailbox magic (`"RLBT"` LE). Stamped last by the host after `host_proto` and
/// `proof_challenge`.
pub const BOOT_MAGIC: u32 = 0x5442_4C52;
/// Data section magic (`"RLHD"` LE). Stamped by the host after `pad_index` and `device_type`.
pub const PAD_MAGIC: u32 = 0x4448_4C52;
/// Channel proof magic (`"RLCP"` LE).
pub const PROOF_MAGIC: u32 = 0x5043_4C52;

/// Sealed channel protocol version. Mismatches fail closed on both sides.
pub const VHID_PROTO_VERSION: u32 = 1;
/// Driver behavior revision stamped beside `driver_proto`.
pub const VHID_DRIVER_REV: u32 = 1;

/// Custom `DEVPROPKEY` GUID used by the host (`SwDeviceCreate` `DEVPROPERTY`) to hand each
/// devnode its random 128-bit mailbox suffix (`DEVPROP_TYPE_STRING`, 32 lowercase hex chars).
pub const MAILBOX_SUFFIX_PROPKEY_GUID: u128 = 0x6b2f_4d91_8e3a_4c70_9a5d_1f2e_7b40_91a1;
/// Custom `DEVPROPKEY` PID for [`MAILBOX_SUFFIX_PROPKEY_GUID`].
pub const MAILBOX_SUFFIX_PROPKEY_PID: u32 = 2;

/// Prefix of the per-pad bootstrap mailbox name (`Global\rlvhid-boot-<32hex>`).
pub const MAILBOX_PREFIX: &str = "Global\\rlvhid-boot-";
/// Exact ASCII byte length of a formatted mailbox name (`19 + 32 = 51`).
pub const MAILBOX_NAME_LEN: usize = MAILBOX_PREFIX.len() + 32;
/// Exact ASCII character count of the 128-bit hex suffix.
pub const MAILBOX_SUFFIX_HEX_LEN: usize = 32;

/// Feature report ID used by DualSense and DualSense Edge for [`ChannelProof`] challenge-response.
/// Declared as 63 payload bytes (`0x95, 0x3F`, 64 bytes total with ID) in both stock DualSense
/// and DualSense Edge descriptors and unused by SDL, Steam, and `libScePad`.
pub const HID_FEATURE_REPORT_CHANNEL_PROOF: u8 = 0x84;

/// Private two-byte Steam Deck `SET_FEATURE` command that authenticates [`ChannelProof`] using
/// the random 128-bit host challenge from the read-only bootstrap mailbox.
pub const DECK_PROOF_CMD: [u8; 2] = [0xF9, 0x50];

/// USB hardware report cadence for DualSense, DualSense Edge, and Steam Deck (250 Hz = 4 ms).
pub const REPORT_PERIOD_US: u64 = 4_000;

/// Maximum HID report payload bytes stored in `PadShm` (`WRITE_REPORT` / `SET_OUTPUT_REPORT`).
pub const MAX_REPORT_LEN: usize = 64;

/// Maximum bytes read from `SET_FEATURE` (Steam Deck unnumbered feature reports carry a leading
/// `0x00` report ID plus 64 payload bytes = 65 bytes).
pub const MAX_SET_FEATURE_LEN: usize = 65;

/// Maximum game-to-host output reports published into the ring per 4 ms window.
/// Excess writes within the same window are coalesced into one pending slot and flushed at
/// the next window boundary so a tight-loop writer cannot spin the ring or starve the host,
/// while final rumble-stop writes are never lost.
pub const MAX_OUTPUT_REPORTS_PER_WINDOW: u32 = 4;

/// Output rate-limiter window duration in microseconds (matches one 250 Hz report period).
pub const OUTPUT_WINDOW_US: u64 = REPORT_PERIOD_US;

/// Output-report ring depth inside the single 4096-byte [`PadShm`] page.
pub const OUT_RING_LEN: u32 = 56;
pub const OUT_RING_LEN_USIZE: usize = OUT_RING_LEN as usize;

/// Maximum proof challenge-response rounds after the HID interface responds before failing cleanly.
pub const MAX_PROOF_ATTEMPTS: u32 = 4;

/// Maximum inter-poll gap (ms) counted as continuous awake polling for heartbeat liveness.
/// Larger gaps (such as S0ix/S3 sleep or a paused host) are not counted as driver hang time.
pub const MAX_AWAKE_POLL_GAP_MS: u64 = 500;

/// Continuous awake time (ms) without a driver heartbeat increment before declaring wedged.
pub const HEARTBEAT_STALE_MS: u64 = 1_000;

/// Exact byte size of [`PadShm`] (one 4 KiB page).
pub const PAD_SHM_SIZE: usize = 4096;
/// Exact byte size of [`PadBootstrap`].
pub const PAD_BOOTSTRAP_SIZE: usize = 48;

/// NTSTATUS `STATUS_DEVICE_CONFIGURATION_ERROR` returned on unknown HWID.
pub const STATUS_NO_PAD_IDENTITY: i32 = 0xC000_0182u32 as i32;

/// HID string IDs passed in `IOCTL_HID_GET_STRING` (low 16 bits).
pub const HID_STRING_ID_IMANUFACTURER: u16 = 14;
pub const HID_STRING_ID_IPRODUCT: u16 = 15;
pub const HID_STRING_ID_ISERIALNUMBER: u16 = 16;

/// `CTL_CODE(FILE_DEVICE_KEYBOARD, id, METHOD_NEITHER, FILE_ANY_ACCESS)` used between
/// `mshidumdf.sys` and a UMDF2 HID minidriver (`hidport.h`).
pub const fn umdf_hid_ioctl(id: u32) -> u32 {
    (0x0000_000Bu32 << 16) | (id << 2) | 3
}
pub const IOCTL_HID_GET_DEVICE_DESCRIPTOR: u32 = umdf_hid_ioctl(0);
pub const IOCTL_HID_GET_REPORT_DESCRIPTOR: u32 = umdf_hid_ioctl(1);
pub const IOCTL_HID_READ_REPORT: u32 = umdf_hid_ioctl(2);
pub const IOCTL_HID_WRITE_REPORT: u32 = umdf_hid_ioctl(3);
pub const IOCTL_HID_GET_STRING: u32 = umdf_hid_ioctl(4);
pub const IOCTL_HID_GET_DEVICE_ATTRIBUTES: u32 = umdf_hid_ioctl(9);
pub const IOCTL_UMDF_HID_SET_FEATURE: u32 = umdf_hid_ioctl(20);
pub const IOCTL_UMDF_HID_GET_FEATURE: u32 = umdf_hid_ioctl(21);
pub const IOCTL_UMDF_HID_SET_OUTPUT_REPORT: u32 = umdf_hid_ioctl(22);
pub const IOCTL_UMDF_HID_GET_INPUT_REPORT: u32 = umdf_hid_ioctl(23);

/// `device_type` wire values for the three v1 identities.
pub const DEVTYPE_DUALSENSE: u8 = 0;
pub const DEVTYPE_DUALSENSE_EDGE: u8 = 1;
pub const DEVTYPE_STEAM_DECK: u8 = 2;

/// DualSense Edge `buttons[2]` (byte 10) bit positions (SDL / Linux `hid-playstation`).
pub const EDGE_BTN_FN_LEFT: u8 = 0x10;
pub const EDGE_BTN_FN_RIGHT: u8 = 0x20;
pub const EDGE_BTN_BACK_LEFT: u8 = 0x40;
pub const EDGE_BTN_BACK_RIGHT: u8 = 0x80;

/// Supported v1 virtual HID pad identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PadKind {
    DualSense = DEVTYPE_DUALSENSE,
    DualSenseEdge = DEVTYPE_DUALSENSE_EDGE,
    SteamDeck = DEVTYPE_STEAM_DECK,
}

impl PadKind {
    pub const ALL: [Self; 3] = [Self::DualSense, Self::DualSenseEdge, Self::SteamDeck];

    pub const fn from_devtype(devtype: u8) -> Option<Self> {
        match devtype {
            DEVTYPE_DUALSENSE => Some(Self::DualSense),
            DEVTYPE_DUALSENSE_EDGE => Some(Self::DualSenseEdge),
            DEVTYPE_STEAM_DECK => Some(Self::SteamDeck),
            _ => None,
        }
    }

    pub const fn devtype(self) -> u8 {
        self as u8
    }

    pub const fn vid_pid(self) -> (u16, u16) {
        match self {
            Self::DualSense => (0x054C, 0x0CE6),
            Self::DualSenseEdge => (0x054C, 0x0DF2),
            Self::SteamDeck => (0x28DE, 0x1205),
        }
    }

    pub const fn version(self) -> u16 {
        match self {
            Self::DualSense | Self::DualSenseEdge => 0x0100,
            Self::SteamDeck => 0x0300,
        }
    }

    /// Ephemeral `SwDeviceCreate` hardware ID matched by `rubylight_vhid.inx`.
    /// Never uses `root\` so no persistent Device Manager devnodes can be created.
    pub const fn hwid(self) -> &'static str {
        match self {
            Self::DualSense => "rl_dualsense",
            Self::DualSenseEdge => "rl_dualsenseedge",
            Self::SteamDeck => "rl_steamdeck",
        }
    }

    /// Stable deterministic `SwDeviceCreate` instance-ID prefix (paired with `_{slot}`) so
    /// reconnecting a pad reuses the same PnP devnode instead of leaking ghost `SWD\` nodes.
    pub const fn instance_prefix(self) -> &'static str {
        match self {
            Self::DualSense => "DualSense",
            Self::DualSenseEdge => "DualSenseEdge",
            Self::SteamDeck => "SteamDeck",
        }
    }

    /// USB `CompatibleIds` value exposed on the `SwDeviceCreate` devnode so `libScePad`,
    /// SDL, and Steam recognize the pad as a wired USB controller.
    pub const fn compatible_id(self) -> &'static str {
        match self {
            Self::DualSense => "USB\\VID_054C&PID_0CE6&MI_03",
            Self::DualSenseEdge => "USB\\VID_054C&PID_0DF2&MI_03",
            Self::SteamDeck => "USB\\VID_28DE&PID_1205&MI_02",
        }
    }

    pub const fn manufacturer(self) -> &'static str {
        match self {
            Self::DualSense | Self::DualSenseEdge => "Sony Interactive Entertainment",
            Self::SteamDeck => "Valve Software",
        }
    }

    pub const fn product(self) -> &'static str {
        match self {
            Self::DualSense => "DualSense Wireless Controller",
            Self::DualSenseEdge => "DualSense Edge Wireless Controller",
            Self::SteamDeck => "Steam Deck Controller",
        }
    }

    pub const fn report_descriptor(self) -> &'static [u8] {
        match self {
            Self::DualSense => ds5_profile::REPORT_DESCRIPTOR,
            Self::DualSenseEdge => &DUALSENSE_EDGE_RDESC,
            Self::SteamDeck => &STEAM_DECK_RDESC,
        }
    }

    pub const fn neutral_report(self) -> &'static [u8; 64] {
        match self {
            Self::DualSense | Self::DualSenseEdge => &DUALSENSE_NEUTRAL,
            Self::SteamDeck => &STEAM_DECK_NEUTRAL,
        }
    }

    pub const fn input_report_id(self) -> u8 {
        match self {
            Self::DualSense | Self::DualSenseEdge => 0x01,
            Self::SteamDeck => 0x00,
        }
    }

    pub const fn is_dualsense_family(self) -> bool {
        matches!(self, Self::DualSense | Self::DualSenseEdge)
    }

    /// Deterministic non-computer `ContainerId` for this pad slot (`RLVH` namespace).
    pub const fn container_id(self, index: u8) -> u128 {
        0x524c_5648_0000_4000_8000_0000_0000_0000u128
            | ((self.devtype() as u128) << 8)
            | (index as u128)
    }

    /// HID `HID_DEVICE_ATTRIBUTES` (32 bytes).
    pub const fn hid_attributes(self) -> [u8; 32] {
        let (vid, pid) = self.vid_pid();
        let ver = self.version();
        let mut a = [0u8; 32];
        a[0] = 32;
        a[4] = vid as u8;
        a[5] = (vid >> 8) as u8;
        a[6] = pid as u8;
        a[7] = (pid >> 8) as u8;
        a[8] = ver as u8;
        a[9] = (ver >> 8) as u8;
        a
    }

    /// HID `HID_DESCRIPTOR` (9 bytes) referencing this identity's report descriptor length.
    pub const fn hid_descriptor(self) -> [u8; 9] {
        let rlen = self.report_descriptor().len() as u16;
        [
            9,    // bLength
            0x21, // HID_HID_DESCRIPTOR_TYPE
            0x11,
            0x01, // bcdHID 1.11
            0x00, // bCountry
            0x01, // bNumDescriptors
            0x22, // HID_REPORT_DESCRIPTOR_TYPE
            rlen as u8,
            (rlen >> 8) as u8,
        ]
    }
}

/// Resolve a `PadKind` from a multi-sz or ASCII hardware-ID string.
/// Checks `rl_dualsenseedge` before `rl_dualsense` so prefix overlap never misclassifies.
pub fn pad_kind_from_hwids(ids: &str) -> Option<PadKind> {
    const TOKENS: [(&str, PadKind); 3] = [
        ("rl_dualsenseedge", PadKind::DualSenseEdge),
        ("rl_dualsense", PadKind::DualSense),
        ("rl_steamdeck", PadKind::SteamDeck),
    ];
    for (token, kind) in TOKENS {
        if contains_ascii_case_insensitive(ids, token) {
            return Some(kind);
        }
    }
    None
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    let mut i = 0;
    while i + n.len() <= h.len() {
        let mut matched = true;
        let mut j = 0;
        while j < n.len() {
            if !h[i + j].eq_ignore_ascii_case(&n[j]) {
                matched = false;
                break;
            }
            j += 1;
        }
        if matched {
            return true;
        }
        i += 1;
    }
    false
}

/// Parse pad index from `DEVPKEY_Device_LocationInfo` (`"RubylightVhidPad:<index>"`).
pub fn parse_pad_index_location(location: &str) -> Option<u8> {
    let rest = location.strip_prefix("RubylightVhidPad:")?;
    let mut val: u16 = 0;
    let mut seen = false;
    for b in rest.bytes() {
        if b == 0 {
            break;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        seen = true;
        val = val.checked_mul(10)?.checked_add(u16::from(b - b'0'))?;
        if val > 15 {
            return None;
        }
    }
    seen.then_some(val as u8)
}

/// Encode 16 random bytes into 32 lowercase ASCII hex bytes.
pub fn encode_suffix_hex(suffix: &[u8; 16]) -> [u8; MAILBOX_SUFFIX_HEX_LEN] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; MAILBOX_SUFFIX_HEX_LEN];
    let mut i = 0;
    while i < 16 {
        out[i * 2] = HEX[(suffix[i] >> 4) as usize];
        out[i * 2 + 1] = HEX[(suffix[i] & 0x0F) as usize];
        i += 1;
    }
    out
}

/// Validate a 32-character ASCII hex mailbox suffix and format `Global\rlvhid-boot-<32hex>`.
pub fn format_mailbox_name_from_hex(suffix_hex: &str) -> Option<[u8; MAILBOX_NAME_LEN]> {
    let trimmed = suffix_hex.trim_end_matches('\0');
    let bytes = trimmed.as_bytes();
    if bytes.len() != MAILBOX_SUFFIX_HEX_LEN || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0u8; MAILBOX_NAME_LEN];
    let prefix = MAILBOX_PREFIX.as_bytes();
    out[..prefix.len()].copy_from_slice(prefix);
    let mut i = 0;
    while i < MAILBOX_SUFFIX_HEX_LEN {
        out[prefix.len() + i] = bytes[i].to_ascii_lowercase();
        i += 1;
    }
    Some(out)
}

/// Format `Global\rlvhid-boot-<32hex>` directly from 16 random bytes.
pub fn format_mailbox_name(suffix: &[u8; 16]) -> [u8; MAILBOX_NAME_LEN] {
    let hex = encode_suffix_hex(suffix);
    let mut out = [0u8; MAILBOX_NAME_LEN];
    let prefix = MAILBOX_PREFIX.as_bytes();
    out[..prefix.len()].copy_from_slice(prefix);
    out[prefix.len()..].copy_from_slice(&hex);
    out
}

/// Low MAC octet for PlayStation identities (`DualSense` `0x74..`, `DualSenseEdge` `0x94..`).
pub const fn ps_mac_low(kind: PadKind, index: u8) -> u8 {
    let base: u8 = match kind {
        PadKind::DualSenseEdge => 0x94,
        PadKind::DualSense | PadKind::SteamDeck => 0x74,
    };
    base.wrapping_add(index % 32)
}

/// Write the per-pad USB serial string into `out` (returns ASCII byte length, always 12).
/// SDL and Steam deduplicate devices by serial; Steam rejects `PF`-prefixed Deck serials,
/// so Deck serials start with `FVRL`.
pub fn format_pad_serial(kind: PadKind, index: u8, out: &mut [u8; 16]) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    match kind {
        PadKind::DualSense | PadKind::DualSenseEdge => {
            let low = ps_mac_low(kind, index);
            out[..10].copy_from_slice(b"35533AD6E7");
            out[10] = HEX[(low >> 4) as usize];
            out[11] = HEX[(low & 0x0F) as usize];
            12
        }
        PadKind::SteamDeck => {
            out[..8].copy_from_slice(b"FVRL524C");
            out[8] = b'0';
            out[9] = b'0';
            out[10] = HEX[(index >> 4) as usize];
            out[11] = HEX[(index & 0x0F) as usize];
            12
        }
    }
}

/// DualSense Edge (`054C:0DF2`) captured USB report descriptor (389 bytes).
/// Versus DualSense: output `0x02` is 47->63 bytes, feature `0xF2` is 15->52, and profile
/// feature slots `0x60..=0x7B` are declared. Feature `0x84` (63 payload bytes) is present.
#[rustfmt::skip]
pub const DUALSENSE_EDGE_RDESC: [u8; 389] = [
    0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x35,
    0x09, 0x33, 0x09, 0x34, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x06, 0x81, 0x02, 0x06,
    0x00, 0xFF, 0x09, 0x20, 0x95, 0x01, 0x81, 0x02, 0x05, 0x01, 0x09, 0x39, 0x15, 0x00, 0x25, 0x07,
    0x35, 0x00, 0x46, 0x3B, 0x01, 0x65, 0x14, 0x75, 0x04, 0x95, 0x01, 0x81, 0x42, 0x65, 0x00, 0x05,
    0x09, 0x19, 0x01, 0x29, 0x0F, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x0F, 0x81, 0x02, 0x06,
    0x00, 0xFF, 0x09, 0x21, 0x95, 0x0D, 0x81, 0x02, 0x06, 0x00, 0xFF, 0x09, 0x22, 0x15, 0x00, 0x26,
    0xFF, 0x00, 0x75, 0x08, 0x95, 0x34, 0x81, 0x02, 0x85, 0x02, 0x09, 0x23, 0x95, 0x3F, 0x91, 0x02,
    0x85, 0x05, 0x09, 0x33, 0x95, 0x28, 0xB1, 0x02, 0x85, 0x08, 0x09, 0x34, 0x95, 0x2F, 0xB1, 0x02,
    0x85, 0x09, 0x09, 0x24, 0x95, 0x13, 0xB1, 0x02, 0x85, 0x0A, 0x09, 0x25, 0x95, 0x1A, 0xB1, 0x02,
    0x85, 0x20, 0x09, 0x26, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0x21, 0x09, 0x27, 0x95, 0x04, 0xB1, 0x02,
    0x85, 0x22, 0x09, 0x40, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0x80, 0x09, 0x28, 0x95, 0x3F, 0xB1, 0x02,
    0x85, 0x81, 0x09, 0x29, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0x82, 0x09, 0x2A, 0x95, 0x09, 0xB1, 0x02,
    0x85, 0x83, 0x09, 0x2B, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0x84, 0x09, 0x2C, 0x95, 0x3F, 0xB1, 0x02,
    0x85, 0x85, 0x09, 0x2D, 0x95, 0x02, 0xB1, 0x02, 0x85, 0xA0, 0x09, 0x2E, 0x95, 0x01, 0xB1, 0x02,
    0x85, 0xE0, 0x09, 0x2F, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0xF0, 0x09, 0x30, 0x95, 0x3F, 0xB1, 0x02,
    0x85, 0xF1, 0x09, 0x31, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0xF2, 0x09, 0x32, 0x95, 0x34, 0xB1, 0x02,
    0x85, 0xF4, 0x09, 0x35, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0xF5, 0x09, 0x36, 0x95, 0x03, 0xB1, 0x02,
    0x85, 0x60, 0x09, 0x41, 0x95, 0x3F, 0xB1, 0x02, 0x85, 0x61, 0x09, 0x42, 0xB1, 0x02, 0x85, 0x62,
    0x09, 0x43, 0xB1, 0x02, 0x85, 0x63, 0x09, 0x44, 0xB1, 0x02, 0x85, 0x64, 0x09, 0x45, 0xB1, 0x02,
    0x85, 0x65, 0x09, 0x46, 0xB1, 0x02, 0x85, 0x68, 0x09, 0x47, 0xB1, 0x02, 0x85, 0x70, 0x09, 0x48,
    0xB1, 0x02, 0x85, 0x71, 0x09, 0x49, 0xB1, 0x02, 0x85, 0x72, 0x09, 0x4A, 0xB1, 0x02, 0x85, 0x73,
    0x09, 0x4B, 0xB1, 0x02, 0x85, 0x74, 0x09, 0x4C, 0xB1, 0x02, 0x85, 0x75, 0x09, 0x4D, 0xB1, 0x02,
    0x85, 0x76, 0x09, 0x4E, 0xB1, 0x02, 0x85, 0x77, 0x09, 0x4F, 0xB1, 0x02, 0x85, 0x78, 0x09, 0x50,
    0xB1, 0x02, 0x85, 0x79, 0x09, 0x51, 0xB1, 0x02, 0x85, 0x7A, 0x09, 0x52, 0xB1, 0x02, 0x85, 0x7B,
    0x09, 0x53, 0xB1, 0x02, 0xC0,
];

/// Steam Deck (`28DE:1205`) controller interface 2 report descriptor (38 bytes):
/// vendor page `0xFFFF`, unnumbered 64-byte input and 64-byte feature reports.
#[rustfmt::skip]
pub const STEAM_DECK_RDESC: [u8; 38] = [
    0x06, 0xFF, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x09, 0x02, 0x09, 0x03, 0x15, 0x00, 0x26, 0xFF, 0x00,
    0x75, 0x08, 0x95, 0x40, 0x81, 0x02, 0x09, 0x06, 0x09, 0x07, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75,
    0x08, 0x95, 0x40, 0xB1, 0x02, 0xC0,
];

/// Neutral USB DualSense / DualSense Edge input report `0x01` (64 bytes).
/// Uses Rubylight's calibration scale (`8192` LSB/g -> `+1 g` at `0x2000` on Y).
pub const DUALSENSE_NEUTRAL: [u8; 64] = {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = 0x80; // LX
    r[2] = 0x80; // LY
    r[3] = 0x80; // RX
    r[4] = 0x80; // RY
    r[8] = 0x08; // neutral hat
    r[25] = 0x20; // accel Y = +8192 (+1 g matching ds5_profile::CALIBRATION)
    r[32] = 0x14; // IMU temperature
    r[33] = 0x80; // touch contact 0 inactive
    r[37] = 0x80; // touch contact 1 inactive
    r[42] = 0x09; // R2 neutral zone
    r[43] = 0x09; // L2 neutral zone
    r[53] = 0x2A; // charged
    r[54] = ds5_profile::USB_STATUS_PLUGGED; // USB data + power
    r
};

/// Neutral Steam Deck input report (64 bytes): `[0x01, 0x00, 0x09 (DECK_STATE), 64]`.
pub const STEAM_DECK_NEUTRAL: [u8; 64] = {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[2] = 0x09;
    r[3] = 0x40;
    r
};

/// Build the shared `ds5_profile::Ds5FeatureState` with this pad's per-slot MAC so
/// `rubylight_vhid` answers every declared DualSense feature from the single `ds5_profile` table.
pub const fn dualsense_feature_state(
    kind: PadKind,
    index: u8,
    sensors_enabled: bool,
) -> ds5_profile::Ds5FeatureState {
    ds5_profile::Ds5FeatureState {
        address: [ps_mac_low(kind, index), 0xE7, 0xD6, 0x3A, 0x53, 0x35],
        sensors_enabled,
    }
}

/// Whether `report_id` is one of the DualSense Edge-only profile feature slots (`0x60..=0x7B`).
const fn is_dualsense_edge_profile_feature(report_id: u8) -> bool {
    matches!(report_id, 0x60..=0x65 | 0x68 | 0x70..=0x7B)
}

/// Extract the 32-bit `HostTimestamp` (bytes `33..37`) from a DualSense/Edge output report `0x02`
/// so the driver can echo it in input report `0x01` bytes `44..48` like a real wired DualSense.
pub const fn extract_dualsense_host_timestamp(kind: PadKind, report: &[u8]) -> Option<u32> {
    if kind.is_dualsense_family()
        && report.len() >= 37
        && report[0] == ds5_profile::OUTPUT_REPORT_ID
    {
        Some(u32::from_le_bytes([
            report[33], report[34], report[35], report[36],
        ]))
    } else {
        None
    }
}

/// Steam Deck `GET_FEATURE` reply to the last normal `SET_FEATURE` command (command byte first).
pub fn deck_feature_reply(last_set: &[u8], serial: &[u8]) -> [u8; 64] {
    const ID_GET_ATTRIBUTES_VALUES: u8 = 0x83;
    const ID_GET_STRING_ATTRIBUTE: u8 = 0xAE;
    const ID_GET_CHIP_ID: u8 = 0xBA;
    const ATTRIB_STR_UNIT_SERIAL: u8 = 0x01;

    let cmd = last_set.first().copied().unwrap_or(ID_GET_STRING_ATTRIBUTE);
    let mut r = [0u8; 64];
    match cmd {
        ID_GET_ATTRIBUTES_VALUES => {
            r[0] = ID_GET_ATTRIBUTES_VALUES;
            r[1] = 0x2D;
            let attrs: [(u8, u32); 9] = [
                (0x01, 0x1205),      // ATTRIB_PRODUCT_ID
                (0x02, 0),           // ATTRIB_CAPABILITIES
                (0x0A, 0x6408_9000), // ATTRIB_BOOTLOADER_BUILD_TIME
                (0x04, 0x66A8_C000), // ATTRIB_FIRMWARE_BUILD_TIME
                (0x09, 0x2E),        // ATTRIB_BOARD_REVISION
                (0x0B, 0x0FA0),      // ATTRIB_CONNECTION_INTERVAL_IN_US (4 ms)
                (0x0D, 0),
                (0x0C, 0),
                (0x0E, 0),
            ];
            let mut off = 2;
            for (id, val) in attrs {
                r[off] = id;
                r[off + 1..off + 5].copy_from_slice(&val.to_le_bytes());
                off += 5;
            }
        }
        ID_GET_STRING_ATTRIBUTE => {
            let attr = last_set.get(2).copied().unwrap_or(ATTRIB_STR_UNIT_SERIAL);
            let len = serial.len().min(19);
            r[0] = ID_GET_STRING_ATTRIBUTE;
            r[1] = 20;
            r[2] = attr;
            r[3..3 + len].copy_from_slice(&serial[..len]);
        }
        ID_GET_CHIP_ID => {
            r[..3].copy_from_slice(&[ID_GET_CHIP_ID, 0x11, 0x00]);
            let mut i = 0;
            while i < 15 {
                r[3 + i] = i as u8;
                i += 1;
            }
        }
        _ => {
            let n = last_set.len().min(64);
            r[..n].copy_from_slice(&last_set[..n]);
        }
    }
    r
}

/// Stamp the identity's own report sequence, sensor clocks, and wired USB status into an
/// outgoing input report. Matches `ds5_profile::encode_input` and RL#601:
/// - `SensorTimestamp` (`28..32`): 3 MHz (`elapsed_us * 3`)
/// - `HostTimestamp` echo (`44..48`): last DualSense output `0x02` `HostTimestamp`
/// - `DeviceTimeStamp` (`49..53`): microseconds (`elapsed_us`)
/// - `status[1]` (`54`): `ds5_profile::USB_STATUS_PLUGGED` (`0x18`)
pub fn stamp_report_clock(
    kind: PadKind,
    report: &mut [u8; 64],
    serial: u32,
    elapsed_us: u64,
    host_timestamp: u32,
) {
    match kind {
        PadKind::DualSense | PadKind::DualSenseEdge => {
            report[0] = ds5_profile::INPUT_REPORT_ID;
            report[7] = serial as u8;
            report[12..16].copy_from_slice(&serial.to_le_bytes());
            let sensor_ticks = elapsed_us.wrapping_mul(3) as u32;
            let device_us = elapsed_us as u32;
            report[28..32].copy_from_slice(&sensor_ticks.to_le_bytes());
            report[44..48].copy_from_slice(&host_timestamp.to_le_bytes());
            report[49..53].copy_from_slice(&device_us.to_le_bytes());
            report[54] = ds5_profile::USB_STATUS_PLUGGED;
        }
        PadKind::SteamDeck => {
            report[0] = 0x01;
            report[2] = 0x09;
            report[3] = 0x40;
            report[4..8].copy_from_slice(&serial.to_le_bytes());
        }
    }
}

/// Whether a periodic input report is due at `now_us` given its scheduled `due_us`.
/// Never bursts catch-up frames when a tick arrives late.
pub fn serve_due(now_us: u64, due_us: u64, period_us: u64) -> Option<u64> {
    if now_us < due_us {
        return None;
    }
    let from = if now_us - due_us >= period_us {
        now_us
    } else {
        due_us
    };
    Some(from.saturating_add(period_us))
}

/// Whether `report` carries a valid header/ID for `kind` before latching into the driver.
pub const fn report_valid_for_kind(kind: PadKind, report: &[u8; 64]) -> bool {
    match kind {
        PadKind::DualSense | PadKind::DualSenseEdge => report[0] == 0x01,
        PadKind::SteamDeck => report[0] == 0x01 && report[2] == 0x09 && report[3] == 0x40,
    }
}

/// Driver proof returned over the device stack after the caller proves knowledge of the
/// random 128-bit `proof_challenge` stored by `LocalSystem` in the read-only `boot` mailbox.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelProof {
    pub magic: u32,
    pub proto: u32,
    pub pad_index: u32,
    pub wudf_pid: u32,
}

impl ChannelProof {
    pub const fn new(pad_index: u32, wudf_pid: u32) -> Self {
        Self {
            magic: PROOF_MAGIC,
            proto: VHID_PROTO_VERSION,
            pad_index,
            wudf_pid,
        }
    }

    pub const fn to_bytes(self) -> [u8; 16] {
        let m = self.magic.to_le_bytes();
        let p = self.proto.to_le_bytes();
        let i = self.pad_index.to_le_bytes();
        let w = self.wudf_pid.to_le_bytes();
        [
            m[0], m[1], m[2], m[3], p[0], p[1], p[2], p[3], i[0], i[1], i[2], i[3], w[0], w[1],
            w[2], w[3],
        ]
    }

    pub const fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 16 {
            return None;
        }
        Some(Self {
            magic: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            proto: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            pad_index: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            wudf_pid: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        })
    }

    /// Parse a DualSense/Edge feature `0x84` reply (`[0x84, ChannelProof(16), ...]`).
    pub fn from_ps_feature_report(b: &[u8]) -> Option<Self> {
        if b.first() != Some(&HID_FEATURE_REPORT_CHANNEL_PROOF) {
            return None;
        }
        Self::from_bytes(b.get(1..)?)
    }

    /// Parse a Steam Deck `GET_FEATURE` proof reply (`[0x00?, DECK_PROOF_CMD(2), ChannelProof(16), ...]`).
    pub fn from_deck_feature_reply(b: &[u8]) -> Option<Self> {
        for off in [0usize, 1] {
            let Some(body) = b.get(off..) else {
                continue;
            };
            if let Some(tail) = body.strip_prefix(&DECK_PROOF_CMD)
                && let Some(proof) = Self::from_bytes(tail)
            {
                return Some(proof);
            }
        }
        None
    }

    pub fn check(&self, expect_pad_index: u32) -> Result<u32, &'static str> {
        if self.magic != PROOF_MAGIC {
            return Err("invalid channel proof magic");
        }
        if self.proto != VHID_PROTO_VERSION {
            return Err("incompatible virtual HID protocol version");
        }
        if self.pad_index != expect_pad_index {
            return Err("channel proof pad index mismatch");
        }
        if self.wudf_pid == 0 {
            return Err("channel proof reported pid 0");
        }
        Ok(self.wudf_pid)
    }
}

/// 48-byte per-pad bootstrap mailbox (`Global\rlvhid-boot-<32hex>`, DACL `SY:GA, LS:GR`).
/// Read-only for `LocalService` (`WUDFHost.exe`); written exclusively by the `LocalSystem` host.
/// `challenge_seq` is an even/odd seqlock protecting `proof_challenge` across host retries.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadBootstrap {
    pub magic: u32,
    pub host_proto: u32,
    pub data_handle: u64,
    pub handle_pid: u32,
    pub handle_seq: u32,
    pub proof_challenge: [u8; 16],
    pub challenge_seq: u32,
    pub _reserved: u32,
}

/// One 68-byte output-report slot in [`PadShm::out_ring`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutSlot {
    pub len: u32,
    pub data: [u8; 64],
}

impl Default for OutSlot {
    fn default() -> Self {
        Self {
            len: 0,
            data: [0; 64],
        }
    }
}

/// Single-page (4096 B) unnamed `LocalSystem`-owned shared-memory channel between host and driver.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PadShm {
    pub magic: u32,
    pub _reserved0: u32,
    pub input: [u8; 64],
    pub device_type: u8,
    pub _pad0: [u8; 3],
    pub driver_proto: u32,
    pub driver_heartbeat: u32,
    pub pad_index: u32,
    pub ring_head: u32,
    pub out_ring_len: u32,
    pub input_gen: u32,
    pub driver_rev: u32,
    pub _reserved1: [u8; 152],
    pub out_ring: [OutSlot; OUT_RING_LEN_USIZE],
    pub _reserved2: [u8; 32],
}

// Compile-time ABI layout pins shared between host and UMDF2 driver.
const _: () = {
    assert!(size_of::<ChannelProof>() == 16);
    assert!(offset_of!(ChannelProof, magic) == 0);
    assert!(offset_of!(ChannelProof, proto) == 4);
    assert!(offset_of!(ChannelProof, pad_index) == 8);
    assert!(offset_of!(ChannelProof, wudf_pid) == 12);

    assert!(size_of::<PadBootstrap>() == PAD_BOOTSTRAP_SIZE);
    assert!(offset_of!(PadBootstrap, magic) == 0);
    assert!(offset_of!(PadBootstrap, host_proto) == 4);
    assert!(offset_of!(PadBootstrap, data_handle) == 8);
    assert!(offset_of!(PadBootstrap, handle_pid) == 16);
    assert!(offset_of!(PadBootstrap, handle_seq) == 20);
    assert!(offset_of!(PadBootstrap, proof_challenge) == 24);
    assert!(offset_of!(PadBootstrap, challenge_seq) == 40);

    assert!(size_of::<OutSlot>() == 68);
    assert!(size_of::<PadShm>() == PAD_SHM_SIZE);
    assert!(offset_of!(PadShm, magic) == 0);
    assert!(offset_of!(PadShm, input) == 8);
    assert!(offset_of!(PadShm, device_type) == 72);
    assert!(offset_of!(PadShm, driver_proto) == 76);
    assert!(offset_of!(PadShm, driver_heartbeat) == 80);
    assert!(offset_of!(PadShm, pad_index) == 84);
    assert!(offset_of!(PadShm, ring_head) == 88);
    assert!(offset_of!(PadShm, out_ring_len) == 92);
    assert!(offset_of!(PadShm, input_gen) == 96);
    assert!(offset_of!(PadShm, driver_rev) == 100);
    assert!(offset_of!(PadShm, out_ring) == 256);
};

/// Byte offsets into [`PadBootstrap`] and [`PadShm`] for atomic shared-memory accessors.
pub mod offsets {
    use super::{OutSlot, PadBootstrap, PadShm};
    use core::mem::{offset_of, size_of};

    pub const BOOT_MAGIC: usize = offset_of!(PadBootstrap, magic);
    pub const BOOT_HOST_PROTO: usize = offset_of!(PadBootstrap, host_proto);
    pub const BOOT_DATA_HANDLE: usize = offset_of!(PadBootstrap, data_handle);
    pub const BOOT_HANDLE_PID: usize = offset_of!(PadBootstrap, handle_pid);
    pub const BOOT_HANDLE_SEQ: usize = offset_of!(PadBootstrap, handle_seq);
    pub const BOOT_PROOF_CHALLENGE: usize = offset_of!(PadBootstrap, proof_challenge);
    pub const BOOT_CHALLENGE_SEQ: usize = offset_of!(PadBootstrap, challenge_seq);

    pub const SHM_MAGIC: usize = offset_of!(PadShm, magic);
    pub const SHM_INPUT: usize = offset_of!(PadShm, input);
    pub const SHM_DEVICE_TYPE: usize = offset_of!(PadShm, device_type);
    pub const SHM_DRIVER_PROTO: usize = offset_of!(PadShm, driver_proto);
    pub const SHM_DRIVER_HEARTBEAT: usize = offset_of!(PadShm, driver_heartbeat);
    pub const SHM_PAD_INDEX: usize = offset_of!(PadShm, pad_index);
    pub const SHM_RING_HEAD: usize = offset_of!(PadShm, ring_head);
    pub const SHM_OUT_RING_LEN: usize = offset_of!(PadShm, out_ring_len);
    pub const SHM_INPUT_GEN: usize = offset_of!(PadShm, input_gen);
    pub const SHM_DRIVER_REV: usize = offset_of!(PadShm, driver_rev);
    pub const SHM_OUT_RING: usize = offset_of!(PadShm, out_ring);
    pub const OUT_SLOT_SIZE: usize = size_of::<OutSlot>();
}

// ================================================================================================
// C2 Security State Machine: Read-Only Random Mailbox + Owner/DACL Check + One-Shot Adoption
// ================================================================================================

/// Result of checking BOTH kernel object owner SID AND DACL on a duplicated section handle
/// BEFORE mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionSecurity {
    /// Owner SID is strictly `S-1-5-18` (`NT AUTHORITY\SYSTEM`) AND non-NULL DACL grants access
    /// exclusively to `S-1-5-18` (no `LocalService`, `Users`, or other ACEs).
    LocalSystemOnly,
    /// Owner SID is not `S-1-5-18`, DACL is NULL, or DACL contains any non-SYSTEM ACE.
    Untrusted,
    /// `GetSecurityInfo` failed or returned malformed descriptor metadata.
    QueryFailed,
}

/// Header fields verified after mapping a verified `LocalSystem`-only section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionHeader {
    pub magic: u32,
    pub pad_index: u32,
    pub mapped_len: usize,
}

/// Verdict of one [`MailboxState::evaluate`] pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxVerdict {
    /// Mailbox not initialized yet (`magic != BOOT_MAGIC`).
    WaitingForHost,
    /// Protocol mismatch: fail closed and never adopt.
    ProtoMismatch { host_proto: u32 },
    /// Driver is already permanently adopted (one-shot guard); ignore any further deliveries.
    AlreadyAdopted,
    /// Waiting for a new delivery targeted at this PID.
    NoNewDelivery,
    /// Ready to inspect the handle's owner SID + DACL before mapping.
    InspectHandle { handle: u64, seq: u32 },
}

/// Verdict of [`MailboxState::verify_and_adopt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdoptResult {
    /// Section verified (`LocalSystemOnly` owner + DACL, magic, pad_index, size) and permanently
    /// adopted. Caller may now close the duplicated handle (the mapped view keeps the section live).
    Adopted,
    /// Refused because a section was already adopted (one-shot invariant). Never close handle.
    RejectedAlreadyAdopted,
    /// Refused before mapping because owner/DACL failed `LocalSystemOnly`. Never close handle.
    RejectedSecurity,
    /// Refused because the mapped section header failed validation. Never close handle.
    RejectedHeader,
}

impl AdoptResult {
    /// Only an adopted duplicated handle may be closed by the driver; untrusted or rejected
    /// handle numbers may point to unrelated WDF/Win32 handles inside `WUDFHost`.
    pub const fn should_close_handle(self) -> bool {
        matches!(self, Self::Adopted)
    }
}

/// Pure, `#![forbid(unsafe_code)]` state machine governing `WUDFHost` bootstrap mailbox adoption.
#[derive(Clone, Copy, Debug)]
pub struct MailboxState {
    expected_pad_index: u32,
    my_pid: u32,
    adopted: bool,
    last_seen_seq: u32,
}

impl MailboxState {
    pub const fn new(expected_pad_index: u32, my_pid: u32) -> Self {
        Self {
            expected_pad_index,
            my_pid,
            adopted: false,
            last_seen_seq: 0,
        }
    }

    pub const fn is_adopted(&self) -> bool {
        self.adopted
    }

    /// Inspect the current `PadBootstrap` snapshot and decide the next action.
    pub fn evaluate(&self, boot: &PadBootstrap) -> MailboxVerdict {
        if self.adopted {
            return MailboxVerdict::AlreadyAdopted;
        }
        if boot.magic != BOOT_MAGIC {
            return MailboxVerdict::WaitingForHost;
        }
        if boot.host_proto != VHID_PROTO_VERSION {
            return MailboxVerdict::ProtoMismatch {
                host_proto: boot.host_proto,
            };
        }
        if boot.handle_seq == 0
            || boot.handle_seq == self.last_seen_seq
            || boot.handle_pid != self.my_pid
            || boot.data_handle == 0
        {
            return MailboxVerdict::NoNewDelivery;
        }
        MailboxVerdict::InspectHandle {
            handle: boot.data_handle,
            seq: boot.handle_seq,
        }
    }

    /// Complete verification of a candidate duplicated handle from [`MailboxVerdict::InspectHandle`].
    /// `map_and_read_header` is invoked ONLY if `security == SectionSecurity::LocalSystemOnly`.
    pub fn verify_and_adopt(
        &mut self,
        seq: u32,
        security: SectionSecurity,
        map_and_read_header: impl FnOnce() -> Option<SectionHeader>,
    ) -> AdoptResult {
        if self.adopted {
            return AdoptResult::RejectedAlreadyAdopted;
        }
        // Record `seq` even on refusal so a bad delivery is not re-probed in a tight loop.
        self.last_seen_seq = seq;
        if security != SectionSecurity::LocalSystemOnly {
            return AdoptResult::RejectedSecurity;
        }
        let Some(header) = map_and_read_header() else {
            return AdoptResult::RejectedHeader;
        };
        if header.magic != PAD_MAGIC
            || header.pad_index != self.expected_pad_index
            || header.mapped_len < PAD_SHM_SIZE
        {
            return AdoptResult::RejectedHeader;
        }
        self.adopted = true;
        AdoptResult::Adopted
    }
}

// ================================================================================================
// Challenge-Based ChannelProof & Feature Handling (No WDFFILEOBJECT / No WdfRequestImpersonate)
// ================================================================================================

/// Outcome of handling `IOCTL_UMDF_HID_SET_FEATURE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetFeatureAction {
    /// Request acknowledged with clamped byte count `written` (`<= 65`).
    Ack { written: usize },
    /// Proof armed after constant-time verification of the 128-bit host mailbox challenge.
    ArmedProof { written: usize },
    /// Proof attempt rejected (wrong challenge, missing mailbox, or already adopted).
    DeniedProof,
    /// Feature write refused (firmware-update/manufacturing report ID, invalid `0x08` payload,
    /// or undeclared report ID — mirrors `ds5_profile` / RL#601).
    Refused,
    /// Steam Deck `0xEB` rumble command to publish to host (subject to rate limiter).
    ForwardToHost {
        written: usize,
        len: usize,
        report: [u8; 64],
    },
}

/// Outcome of handling `IOCTL_UMDF_HID_GET_FEATURE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GetFeatureAction {
    /// Copy `reply[..len]` into output buffer and complete with `STATUS_SUCCESS`.
    Reply { len: usize, reply: [u8; 64] },
    /// Proof was not armed (or pad is already adopted).
    AccessDenied,
    /// Unsupported feature report ID.
    NotImplemented,
}

#[inline]
fn ct_eq_16(a: &[u8], b: &[u8; 16]) -> bool {
    if a.len() != 16 {
        return false;
    }
    let mut diff = 0u8;
    let mut i = 0;
    while i < 16 {
        diff |= a[i] ^ b[i];
        i += 1;
    }
    diff == 0
}

#[inline]
fn is_nonzero_16(b: &[u8; 16]) -> bool {
    let mut acc = 0u8;
    let mut i = 0;
    while i < 16 {
        acc |= b[i];
        i += 1;
    }
    acc != 0
}

/// Feature-report handler and challenge-authenticated [`ChannelProof`] latch.
///
/// - Only the `LocalSystem` host knows the random 128-bit `proof_challenge` in the read-only
///   `boot` mailbox (`D:P(A;;GA;;;SY)(A;;GR;;;LS)`).
/// - When `mshidumdf` preserves a non-zero `WDFFILEOBJECT` (`file_key != 0`), the armed proof is
///   strictly bound to that caller handle so another program or Steam calling `GET_FEATURE` in
///   between `SET_FEATURE` and `GET_FEATURE` cannot steal or spoil it.
/// - When `mshidumdf` strips `WDFFILEOBJECT` (`file_key == 0`):
///   - DualSense / Edge (`0x84`, unused by games/SDL/Steam) keeps proof armed until `is_adopted`
///     so a spinning `GET_FEATURE(0x84)` attacker cannot DoS attachment.
///   - Steam Deck (shared unnumbered `GET_FEATURE`) stays one-shot; if Steam races in that ~1 ms
///     window it ignores the mismatched `0xF9 0x50` command byte and retries its query, while the
///     host rotates to a fresh 128-bit challenge (up to [`MAX_PROOF_ATTEMPTS`]).
/// - Once `PadShm` is adopted (`is_adopted == true`), proof arming and replies are permanently
///   disabled for the remainder of the pad's lifetime.
#[derive(Clone, Copy, Debug)]
pub struct FeatureState {
    /// `Some(file_key)` when proof is armed (`0` means `WDFFILEOBJECT` was unavailable).
    proof_armed: Option<usize>,
    ds5_sensors_enabled: bool,
    last_steam_set: [u8; 64],
}

impl Default for FeatureState {
    fn default() -> Self {
        Self::new()
    }
}

impl FeatureState {
    pub const fn new() -> Self {
        Self {
            proof_armed: None,
            ds5_sensors_enabled: true,
            last_steam_set: [0; 64],
        }
    }

    fn verify_challenge(
        is_adopted: bool,
        boot_challenge: Option<[u8; 16]>,
        submitted: &[u8],
    ) -> bool {
        if is_adopted {
            return false;
        }
        let Some(expected) = boot_challenge else {
            return false;
        };
        is_nonzero_16(&expected) && ct_eq_16(submitted, &expected)
    }

    /// Process a `SET_FEATURE` payload (up to 65 bytes for Steam Deck unnumbered reports,
    /// 64 bytes for numbered DualSense/Edge reports).
    pub fn on_set_feature(
        &mut self,
        file_key: usize,
        is_adopted: bool,
        boot_challenge: Option<[u8; 16]>,
        kind: PadKind,
        raw_bytes: &[u8],
    ) -> SetFeatureAction {
        if is_adopted {
            self.proof_armed = None;
        }
        if kind != PadKind::SteamDeck {
            let clamped_len = clamp_report_len(raw_bytes.len());
            let bytes = &raw_bytes[..clamped_len];
            let Some(&id) = bytes.first() else {
                return SetFeatureAction::Refused;
            };
            if id == HID_FEATURE_REPORT_CHANNEL_PROOF {
                let submitted = bytes.get(1..17).unwrap_or(&[]);
                if Self::verify_challenge(is_adopted, boot_challenge, submitted) {
                    self.proof_armed = Some(file_key);
                    return SetFeatureAction::ArmedProof {
                        written: clamped_len,
                    };
                }
                return SetFeatureAction::DeniedProof;
            }
            if ds5_profile::is_firmware_update_feature(id) {
                return SetFeatureAction::Refused;
            }
            if id == ds5_profile::FEATURE_CONTROL_ID {
                let mut ds5 = dualsense_feature_state(kind, 0, self.ds5_sensors_enabled);
                if ds5_profile::set_feature(id, bytes, &mut ds5) {
                    self.ds5_sensors_enabled = ds5.sensors_enabled;
                    return SetFeatureAction::Ack {
                        written: clamped_len,
                    };
                }
                return SetFeatureAction::Refused;
            }
            let declared = ds5_profile::feature_report_len(id).is_some()
                || (kind == PadKind::DualSenseEdge && is_dualsense_edge_profile_feature(id));
            if declared {
                return SetFeatureAction::Ack {
                    written: clamped_len,
                };
            }
            return SetFeatureAction::Refused;
        }

        // Steam Deck unnumbered 64-byte feature: Windows HidD_SetFeature prepends a 0x00 report ID
        // (total 65 bytes). Strip leading 0x00 BEFORE clamping the 64-byte Steam payload.
        let raw = &raw_bytes[..clamp_feature_len(raw_bytes.len())];
        let (stripped, body_raw) = if raw.first() == Some(&0x00) && raw.len() > 1 {
            (true, &raw[1..])
        } else {
            (false, raw)
        };
        let body_len = clamp_report_len(body_raw.len());
        let body = &body_raw[..body_len];
        let written = body_len + usize::from(stripped);

        if body.starts_with(&DECK_PROOF_CMD) {
            let submitted = body.get(2..18).unwrap_or(&[]);
            if Self::verify_challenge(is_adopted, boot_challenge, submitted) {
                self.proof_armed = Some(file_key);
                return SetFeatureAction::ArmedProof { written };
            }
            return SetFeatureAction::DeniedProof;
        }

        // Normal Steam Deck command: NEVER clobber `self.proof_armed`.
        self.last_steam_set.fill(0);
        self.last_steam_set[..body_len].copy_from_slice(body);

        // Forward ONLY `0xEB` rumble so unhandled `0x8F`/`0xEA` pulses cannot starve rumble-stop.
        if body.first() == Some(&0xEB) {
            let mut report = [0u8; 64];
            let copy_len = body_len.min(63);
            report[1..1 + copy_len].copy_from_slice(&body[..copy_len]);
            return SetFeatureAction::ForwardToHost {
                written,
                len: 64,
                report,
            };
        }

        SetFeatureAction::Ack { written }
    }

    /// Process a `GET_FEATURE` request.
    pub fn on_get_feature(
        &mut self,
        file_key: usize,
        is_adopted: bool,
        kind: PadKind,
        report_id: u8,
        pad_index: u8,
        wudf_pid: u32,
    ) -> GetFeatureAction {
        if is_adopted {
            self.proof_armed = None;
        }
        match kind {
            PadKind::DualSense | PadKind::DualSenseEdge => {
                // Pre-adoption `0x84` serves the sealed challenge-authenticated ChannelProof.
                // Once `PadShm` is adopted, proof replies are permanently disabled and `0x84`
                // falls through to `ds5_profile::get_feature(0x84)` (`[0x84, 0, ...]`, never RLCP)
                // so all 20 declared DualSense feature reports match a real wired pad.
                if !is_adopted && report_id == HID_FEATURE_REPORT_CHANNEL_PROOF {
                    let Some(armed_file) = self.proof_armed else {
                        return GetFeatureAction::AccessDenied;
                    };
                    if armed_file != 0 && file_key != 0 && armed_file != file_key {
                        // Distinct non-zero handle mismatch: refuse without spoiling host's arm.
                        return GetFeatureAction::AccessDenied;
                    }
                    if armed_file != 0 && file_key == armed_file {
                        self.proof_armed = None;
                    }
                    // When `mshidumdf` strips `WDFFILEOBJECT` (`0`), keep `0x84` armed until
                    // `is_adopted == true` so a spinner cannot steal and DoS host attachment.
                    let proof = ChannelProof::new(u32::from(pad_index), wudf_pid);
                    let mut reply = [0u8; 64];
                    reply[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
                    reply[1..17].copy_from_slice(&proof.to_bytes());
                    return GetFeatureAction::Reply { len: 64, reply };
                }

                // DualSense Edge descriptor deltas on top of the shared `ds5_profile` table:
                // `0xF2` is 53 bytes (`0x95, 0x34` + ID) and profile slots `0x60..=0x7B` are 64 B.
                if kind == PadKind::DualSenseEdge {
                    if report_id == 0xF2 {
                        let mut reply = [0u8; 64];
                        reply[0] = 0xF2;
                        return GetFeatureAction::Reply { len: 53, reply };
                    }
                    if is_dualsense_edge_profile_feature(report_id) {
                        let mut reply = [0u8; 64];
                        reply[0] = report_id;
                        return GetFeatureAction::Reply { len: 64, reply };
                    }
                }

                // Single source of truth for all 20 declared DualSense feature reports (`ds5_profile`).
                let ds5 = dualsense_feature_state(kind, pad_index, self.ds5_sensors_enabled);
                let mut reply = [0u8; 64];
                let len = ds5_profile::get_feature(report_id, &mut reply, &ds5);
                if len > 0 {
                    GetFeatureAction::Reply { len, reply }
                } else {
                    GetFeatureAction::NotImplemented
                }
            }
            PadKind::SteamDeck => {
                if let Some(armed_file) = self.proof_armed
                    && (armed_file == 0 || file_key == 0 || armed_file == file_key)
                {
                    self.proof_armed = None;
                    let proof = ChannelProof::new(u32::from(pad_index), wudf_pid);
                    let mut reply = [0u8; 64];
                    reply[..2].copy_from_slice(&DECK_PROOF_CMD);
                    reply[2..18].copy_from_slice(&proof.to_bytes());
                    return GetFeatureAction::Reply { len: 64, reply };
                }
                let mut serial_buf = [0u8; 16];
                let serial_len = format_pad_serial(PadKind::SteamDeck, pad_index, &mut serial_buf);
                let reply = deck_feature_reply(&self.last_steam_set, &serial_buf[..serial_len]);
                GetFeatureAction::Reply { len: 64, reply }
            }
        }
    }
}

/// Sleep-aware driver heartbeat monitor.
///
/// Counts staleness ONLY across continuous awake polling intervals (`poll_gap_ms <=
/// MAX_AWAKE_POLL_GAP_MS`). A gap longer than that (such as S0ix/S3 system sleep while the
/// driver's `tick_loop` is suspended) resets the awake staleness accumulator so waking from
/// sleep never false-trips dead-driver fallback before `EvtDeviceSelfManagedIoRestart` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeartbeatMonitor {
    last_heartbeat: u32,
    stale_awake_ms: u64,
}

impl HeartbeatMonitor {
    pub const fn new(initial_heartbeat: u32) -> Self {
        Self {
            last_heartbeat: initial_heartbeat,
            stale_awake_ms: 0,
        }
    }

    /// Observe `heartbeat` after `poll_gap_ms` elapsed since the previous poll.
    /// Returns `true` while the driver is healthy or within the awake grace window.
    pub fn observe(&mut self, heartbeat: u32, poll_gap_ms: u64) -> bool {
        if heartbeat != self.last_heartbeat {
            self.last_heartbeat = heartbeat;
            self.stale_awake_ms = 0;
            return true;
        }
        if poll_gap_ms > MAX_AWAKE_POLL_GAP_MS {
            // System slept or polling paused: do not count sleep time toward hang detection.
            self.stale_awake_ms = 0;
            return true;
        }
        self.stale_awake_ms = self.stale_awake_ms.saturating_add(poll_gap_ms);
        self.stale_awake_ms <= HEARTBEAT_STALE_MS
    }
}

// ================================================================================================
// C3 Security State Machine: Clamped Report Lengths + Bounded Per-Window Output Rate Limiter
// ================================================================================================

/// Clamp any game-provided HID payload length to [`MAX_REPORT_LEN`] so `set_information`
/// never reports an unclamped `inlen`.
#[inline]
pub const fn clamp_report_len(len: usize) -> usize {
    if len > MAX_REPORT_LEN {
        MAX_REPORT_LEN
    } else {
        len
    }
}

/// Clamp a `SET_FEATURE` buffer length to [`MAX_SET_FEATURE_LEN`] (65 bytes for unnumbered
/// 64-byte Steam Deck feature reports with leading `0x00` report ID).
#[inline]
pub const fn clamp_feature_len(len: usize) -> usize {
    if len > MAX_SET_FEATURE_LEN {
        MAX_SET_FEATURE_LEN
    } else {
        len
    }
}

/// Decision returned by [`OutputRateLimiter::admit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputAdmit {
    /// Empty payload: nothing to publish.
    Empty,
    /// Within per-window budget: publish `report[..len]` immediately.
    PublishNow { len: usize, report: [u8; 64] },
    /// Per-window budget exhausted: coalesced into the pending slot for the next tick flush.
    Coalesced,
}

/// Bounded per-window rate limiter & coalescer for game-to-host output/feedback reports.
#[derive(Clone, Copy, Debug)]
pub struct OutputRateLimiter {
    window_start_us: u64,
    sent_in_window: u32,
    coalesced: Option<(usize, [u8; 64])>,
    pub suppressed_total: u64,
}

impl Default for OutputRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputRateLimiter {
    pub const fn new() -> Self {
        Self {
            window_start_us: 0,
            sent_in_window: 0,
            coalesced: None,
            suppressed_total: 0,
        }
    }

    fn advance_window(&mut self, now_us: u64) {
        if now_us.saturating_sub(self.window_start_us) >= OUTPUT_WINDOW_US {
            self.window_start_us = now_us;
            self.sent_in_window = 0;
        }
    }

    /// Admit one clamped game output report at timestamp `now_us`.
    pub fn admit(&mut self, now_us: u64, raw: &[u8]) -> OutputAdmit {
        let len = clamp_report_len(raw.len());
        if len == 0 {
            return OutputAdmit::Empty;
        }
        self.advance_window(now_us);
        let mut report = [0u8; 64];
        report[..len].copy_from_slice(&raw[..len]);
        if self.sent_in_window < MAX_OUTPUT_REPORTS_PER_WINDOW {
            self.sent_in_window += 1;
            self.coalesced = None;
            OutputAdmit::PublishNow { len, report }
        } else {
            self.suppressed_total = self.suppressed_total.saturating_add(1);
            self.coalesced = Some((len, report));
            OutputAdmit::Coalesced
        }
    }

    /// Called on each driver tick (`now_us`) to flush any coalesced tail report once a new
    /// window begins.
    pub fn flush_due(&mut self, now_us: u64) -> Option<(usize, [u8; 64])> {
        self.advance_window(now_us);
        if self.sent_in_window >= MAX_OUTPUT_REPORTS_PER_WINDOW {
            return None;
        }
        let pending = self.coalesced.take()?;
        self.sent_in_window += 1;
        Some(pending)
    }
}

// ================================================================================================
// Portable Byte-Level PadShm Buffer & Output Ring Drain (Zero-Unsafe, Used by Host & Fake Driver)
// ================================================================================================

/// Host-side output-ring cursor for draining [`PadShm::out_ring`].
#[derive(Clone, Copy, Debug, Default)]
pub struct OutputRingCursor {
    tail: u32,
}

impl OutputRingCursor {
    pub const fn new() -> Self {
        Self { tail: 0 }
    }

    /// Drain pending reports from a 4096-byte `PadShm` image (pure safe slice view for tests
    /// and fake transports). Returns `true` if the ring overflowed and dropped older reports.
    pub fn drain_slice(
        &mut self,
        shm: &[u8; PAD_SHM_SIZE],
        mut on_report: impl FnMut(&[u8]),
    ) -> bool {
        let head = read_u32_le(shm, offsets::SHM_RING_HEAD);
        let ring_len = read_u32_le(shm, offsets::SHM_OUT_RING_LEN);
        if ring_len == 0 || ring_len > OUT_RING_LEN {
            return false;
        }

        let unread = head.wrapping_sub(self.tail);
        if unread == 0 {
            return false;
        }
        let mut overflow = false;
        if unread > ring_len {
            overflow = true;
            self.tail = head.wrapping_sub(ring_len);
        }
        while self.tail != head {
            let slot_idx = (self.tail % ring_len) as usize;
            let off = offsets::SHM_OUT_RING + slot_idx * offsets::OUT_SLOT_SIZE;
            let len = clamp_report_len(read_u32_le(shm, off) as usize);
            if len > 0 {
                on_report(&shm[off + 4..off + 4 + len]);
            }
            self.tail = self.tail.wrapping_add(1);
        }
        overflow
    }
}

/// Pure safe in-memory `PadShm` helper used by Linux unit/fuzz tests and the host fake transport.
#[derive(Clone, Debug)]
pub struct PadShmBuffer {
    pub bytes: [u8; PAD_SHM_SIZE],
    input_gen: u32,
}

impl Default for PadShmBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl PadShmBuffer {
    pub const fn new() -> Self {
        Self {
            bytes: [0u8; PAD_SHM_SIZE],
            input_gen: 0,
        }
    }

    /// Host-side initialization matching the real Windows `PadShm` stamp sequence.
    pub fn stamp_host(&mut self, kind: PadKind, pad_index: u8) {
        self.bytes.fill(0);
        self.input_gen = 0;
        self.bytes[offsets::SHM_INPUT..offsets::SHM_INPUT + 64]
            .copy_from_slice(kind.neutral_report());
        self.bytes[offsets::SHM_DEVICE_TYPE] = kind.devtype();
        write_u32_le(
            &mut self.bytes,
            offsets::SHM_PAD_INDEX,
            u32::from(pad_index),
        );
        write_u32_le(&mut self.bytes, offsets::SHM_OUT_RING_LEN, OUT_RING_LEN);
        write_u32_le(&mut self.bytes, offsets::SHM_MAGIC, PAD_MAGIC);
    }

    /// Host-side seqlock input publication (odd -> copy -> even).
    pub fn publish_input(&mut self, report: &[u8; 64]) {
        self.input_gen = self.input_gen.wrapping_add(1) | 1;
        write_u32_le(&mut self.bytes, offsets::SHM_INPUT_GEN, self.input_gen);
        self.bytes[offsets::SHM_INPUT..offsets::SHM_INPUT + 64].copy_from_slice(report);
        self.input_gen = self.input_gen.wrapping_add(1);
        write_u32_le(&mut self.bytes, offsets::SHM_INPUT_GEN, self.input_gen);
    }

    /// Driver-side seqlock input read. Returns `None` if an odd (in-flight) generation is observed.
    pub fn read_input(&self) -> Option<[u8; 64]> {
        let g1 = read_u32_le(&self.bytes, offsets::SHM_INPUT_GEN);
        if g1 & 1 != 0 {
            return None;
        }
        let mut out = [0u8; 64];
        out.copy_from_slice(&self.bytes[offsets::SHM_INPUT..offsets::SHM_INPUT + 64]);
        let g2 = read_u32_le(&self.bytes, offsets::SHM_INPUT_GEN);
        (g1 == g2).then_some(out)
    }

    /// Driver-side output publication into the 56-slot lossless ring.
    pub fn publish_output(&mut self, report: &[u8]) {
        let len = clamp_report_len(report.len());
        if len == 0 {
            return;
        }
        let head = read_u32_le(&self.bytes, offsets::SHM_RING_HEAD);
        let slot_idx = (head % OUT_RING_LEN) as usize;
        let off = offsets::SHM_OUT_RING + slot_idx * offsets::OUT_SLOT_SIZE;
        write_u32_le(&mut self.bytes, off, len as u32);
        self.bytes[off + 4..off + 4 + 64].fill(0);
        self.bytes[off + 4..off + 4 + len].copy_from_slice(&report[..len]);
        write_u32_le(
            &mut self.bytes,
            offsets::SHM_RING_HEAD,
            head.wrapping_add(1),
        );
    }

    /// Driver-side health stamp (`driver_proto`, `driver_rev`, `driver_heartbeat`).
    pub fn stamp_driver_alive(&mut self) {
        write_u32_le(
            &mut self.bytes,
            offsets::SHM_DRIVER_PROTO,
            VHID_PROTO_VERSION,
        );
        write_u32_le(&mut self.bytes, offsets::SHM_DRIVER_REV, VHID_DRIVER_REV);
        let hb = read_u32_le(&self.bytes, offsets::SHM_DRIVER_HEARTBEAT).wrapping_add(1);
        write_u32_le(&mut self.bytes, offsets::SHM_DRIVER_HEARTBEAT, hb);
    }

    pub fn header(&self) -> SectionHeader {
        SectionHeader {
            magic: read_u32_le(&self.bytes, offsets::SHM_MAGIC),
            pad_index: read_u32_le(&self.bytes, offsets::SHM_PAD_INDEX),
            mapped_len: self.bytes.len(),
        }
    }
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn write_u32_le(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

/// Resolve a `GET_STRING` string ID into its static/formatted ASCII string (returns length).
pub fn resolve_hid_string(
    kind: PadKind,
    index: u8,
    string_id: u16,
    out: &mut [u8; 64],
) -> Option<usize> {
    match string_id {
        0 | HID_STRING_ID_IMANUFACTURER => {
            let b = kind.manufacturer().as_bytes();
            let n = b.len().min(out.len());
            out[..n].copy_from_slice(&b[..n]);
            Some(n)
        }
        1 | HID_STRING_ID_IPRODUCT => {
            let b = kind.product().as_bytes();
            let n = b.len().min(out.len());
            out[..n].copy_from_slice(&b[..n]);
            Some(n)
        }
        2 | HID_STRING_ID_ISERIALNUMBER => {
            let mut serial = [0u8; 16];
            let n = format_pad_serial(kind, index, &mut serial);
            out[..n].copy_from_slice(&serial[..n]);
            Some(n)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
