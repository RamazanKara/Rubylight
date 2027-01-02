// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT
//
// Host side of `rubylight_vhid`, Rubylight's user-mode UMDF2 HID minidriver for DualSense
// (054C:0CE6), DualSense Edge (054C:0DF2), and Steam Deck (28DE:1205).
// Sealed-channel `SwDeviceCreate` + `ChannelProof` + `PadShm` concepts adapted from Punktfunk
// (https://git.unom.io/unom/punktfunk, Copyright (c) 2026 unom - Enrico Bühler, MIT OR
// Apache-2.0) with Rubylight security hardening (random 128-bit mailbox suffix via DEVPROPERTY,
// read-only LocalService mailbox, host challenge-response ChannelProof, single-OpenProcess
// WUDFHost image + LocalService token check, process + heartbeat liveness, and lossless ring).

//! Host transport, report encoder/decoder, and test fake for `rubylight_vhid`.

use anyhow::{Result, bail};
use butterpollo_input_policy::input::Input as Event;
use rubylight_vgamepad_proto::vhid_pad::{
    DUALSENSE_NEUTRAL, EDGE_BTN_BACK_LEFT, EDGE_BTN_BACK_RIGHT, EDGE_BTN_FN_LEFT,
    EDGE_BTN_FN_RIGHT, PadKind,
};
use std::sync::{Arc, atomic::AtomicBool};

/// Transport abstraction behind [`VhidPad`]: implemented by the Windows `SwDeviceCreate` +
/// `PadShm` driver bridge on Windows and by [`fake::FakeVhidTransport`] in tests.
pub trait VhidTransport: Send {
    fn kind(&self) -> PadKind;
    fn publish_input(&mut self, report: &[u8; 64]);
    /// Drain pending game output reports oldest-first; returns `Ok(overflow)` or `Err` on loss.
    fn poll_outputs(&mut self, on_report: &mut dyn FnMut(&[u8])) -> Result<bool>;
    /// Check whether the backing `WUDFHost.exe` and `PadShm` heartbeat are still live.
    fn is_alive(&mut self) -> bool;
}

/// Factory opening one virtual HID pad for `(kind, slot_index, cancel)`.
pub type VhidOpener =
    Arc<dyn Fn(PadKind, u8, &AtomicBool) -> Result<Box<dyn VhidTransport>> + Send + Sync>;

/// Read-only check whether the `rubylight_vhid` UMDF2 package is staged/registered on this PC.
/// Never installs, modifies, or loads any driver.
pub fn driver_present() -> bool {
    #[cfg(windows)]
    {
        win_transport::driver_present_cached()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Default opener for production use: returns `Some` only on Windows when `rubylight_vhid` is
/// already staged/installed; returns `None` otherwise so existing paths stay untouched.
pub fn default_opener() -> Option<VhidOpener> {
    #[cfg(windows)]
    {
        driver_present().then(|| {
            Arc::new(
                |kind: PadKind, slot: u8, cancel: &AtomicBool| -> Result<Box<dyn VhidTransport>> {
                    Ok(Box::new(win_transport::WinVhidTransport::open(
                        kind, slot, cancel,
                    )?))
                },
            ) as VhidOpener
        })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Choose the `rubylight_vhid` [`PadKind`] for a DualSense / DualSense Edge client identity.
pub fn dualsense_pad_kind(identity: Option<(u16, u16)>) -> PadKind {
    match identity {
        Some((0x054C, 0x0DF2)) => PadKind::DualSenseEdge,
        _ => PadKind::DualSense,
    }
}

/// One attached virtual HID controller served through `rubylight_vhid`.
pub struct VhidPad {
    transport: Box<dyn VhidTransport>,
    encoder: PadEncoder,
    feedback: FeedbackDecoder,
    packet: u32,
}

impl VhidPad {
    pub fn open(opener: &VhidOpener, kind: PadKind, slot: u8, cancel: &AtomicBool) -> Result<Self> {
        let mut transport = opener(kind, slot, cancel)?;
        transport.publish_input(kind.neutral_report());
        let mut pad = Self {
            encoder: PadEncoder::new(kind),
            feedback: FeedbackDecoder::default(),
            packet: 1,
            transport,
        };
        pad.publish_current();
        Ok(pad)
    }

    pub fn kind(&self) -> PadKind {
        self.transport.kind()
    }

    pub fn set_dual_touch(&mut self, dual: bool) {
        if let PadEncoder::DualSense(ds) = &mut self.encoder {
            ds.dual_touch = dual;
        }
    }

    pub fn reset_feedback_state(&mut self) {
        self.feedback.reset();
    }

    pub fn apply(&mut self, event: &Event) {
        if self.encoder.apply(event) {
            self.publish_current();
        }
    }

    fn publish_current(&mut self) {
        let report = self.encoder.encode(self.packet);
        self.packet = self.packet.wrapping_add(1);
        self.transport.publish_input(&report);
    }

    /// Drain pending game output reports and translate them into Moonlight feedback packets.
    /// Returns `Err` if the underlying `WUDFHost` exited, hung, or was surprise-removed.
    pub fn feedback(&mut self) -> Result<Vec<(u16, Vec<u8>)>> {
        if !self.transport.is_alive() {
            bail!("rubylight_vhid pad is no longer alive");
        }
        let kind = self.transport.kind();
        let decoder = &mut self.feedback;
        let mut out = Vec::new();
        let _overflow = self.transport.poll_outputs(&mut |raw| {
            decoder.decode(kind, raw, &mut out);
        })?;
        Ok(out)
    }
}

enum PadEncoder {
    DualSense(DualSenseEncoder),
    SteamDeck(butterpollo_input_policy::steam_deck::State),
}

impl PadEncoder {
    fn new(kind: PadKind) -> Self {
        match kind {
            PadKind::DualSense => Self::DualSense(DualSenseEncoder::new(false)),
            PadKind::DualSenseEdge => Self::DualSense(DualSenseEncoder::new(true)),
            PadKind::SteamDeck => {
                Self::SteamDeck(butterpollo_input_policy::steam_deck::State::default())
            }
        }
    }

    fn apply(&mut self, event: &Event) -> bool {
        match self {
            Self::DualSense(ds) => ds.apply(event),
            Self::SteamDeck(deck) => deck.apply(event),
        }
    }

    fn encode(&self, packet: u32) -> [u8; 64] {
        match self {
            Self::DualSense(ds) => ds.input,
            Self::SteamDeck(deck) => deck.report(packet),
        }
    }
}

struct DualSenseEncoder {
    edge: bool,
    dual_touch: bool,
    input: [u8; 64],
    contacts: [Option<(u8, u32)>; 2],
    tracking: u8,
}

impl DualSenseEncoder {
    fn new(edge: bool) -> Self {
        Self {
            edge,
            dual_touch: false,
            input: DUALSENSE_NEUTRAL,
            contacts: [None; 2],
            tracking: 0,
        }
    }

    fn apply(&mut self, event: &Event) -> bool {
        match *event {
            Event::Controller {
                buttons,
                left_trigger,
                right_trigger,
                sticks,
                ..
            } => {
                for (i, v) in sticks.into_iter().enumerate() {
                    self.input[i + 1] = ((32768
                        + if i % 2 == 0 {
                            i32::from(v)
                        } else {
                            -i32::from(v)
                        })
                        >> 8)
                        .clamp(0, 255) as u8;
                }
                self.input[5] = left_trigger;
                self.input[6] = right_trigger;
                let mut b8 = match buttons & 15 {
                    1 => 0,
                    9 => 1,
                    8 => 2,
                    10 => 3,
                    2 => 4,
                    6 => 5,
                    4 => 6,
                    5 => 7,
                    _ => 8,
                };
                for (mask, bit) in [
                    (0x4000u32, 0x10u8),
                    (0x1000, 0x20),
                    (0x2000, 0x40),
                    (0x8000, 0x80),
                ] {
                    if buttons & mask != 0 {
                        b8 |= bit;
                    }
                }
                self.input[8] = b8;
                let mut b9 = (u8::from(left_trigger > 0) * 4) | (u8::from(right_trigger > 0) * 8);
                for (mask, bit) in [
                    (0x0100u32, 0x01u8),
                    (0x0200, 0x02),
                    (0x0020, 0x10),
                    (0x0010, 0x20),
                    (0x0040, 0x40),
                    (0x0080, 0x80),
                ] {
                    if buttons & mask != 0 {
                        b9 |= bit;
                    }
                }
                self.input[9] = b9;
                let mut b10 = u8::from(buttons & 0x0400 != 0)
                    | (u8::from(buttons & 0x10_0000 != 0) * 2)
                    | (u8::from(buttons & 0x20_0000 != 0) * 4);
                if self.edge {
                    // DualSense Edge native back/Fn paddles in buttons[2] bits 4..7.
                    if buttons & 0x01_0000 != 0 {
                        b10 |= EDGE_BTN_BACK_RIGHT;
                    }
                    if buttons & 0x02_0000 != 0 {
                        b10 |= EDGE_BTN_BACK_LEFT;
                    }
                    if buttons & 0x04_0000 != 0 {
                        b10 |= EDGE_BTN_FN_RIGHT;
                    }
                    if buttons & 0x08_0000 != 0 {
                        b10 |= EDGE_BTN_FN_LEFT;
                    }
                }
                self.input[10] = b10;
                true
            }
            Event::Motion { kind, xyz, .. } if matches!(kind, 1 | 2) => {
                // Scale matches `ds5_profile::CALIBRATION` (8192 LSB/g accel, 16 LSB/deg/s gyro).
                let offset = if kind == 1 { 22 } else { 16 };
                let scale = if kind == 1 { 8192. / 9.80665 } else { 16. };
                for (i, v) in xyz.into_iter().enumerate() {
                    let value = (v * scale).clamp(-32768., 32767.) as i16;
                    self.input[offset + i * 2..offset + i * 2 + 2]
                        .copy_from_slice(&value.to_le_bytes());
                }
                true
            }
            Event::ControllerTouch {
                touchpad,
                event,
                pointer,
                x,
                y,
                ..
            } if touchpad <= u8::from(self.dual_touch) => {
                if event == 7 {
                    self.contacts = [None; 2];
                    self.input[33] |= 0x80;
                    self.input[37] |= 0x80;
                    return true;
                }
                let key = (touchpad, pointer);
                let existing = self.contacts.iter().position(|p| *p == Some(key));
                if matches!(event, 2 | 4 | 6) {
                    if let Some(i) = existing {
                        self.contacts[i] = None;
                        self.input[33 + i * 4] |= 0x80;
                        return true;
                    }
                    return false;
                }
                if matches!(event, 1 | 3)
                    && let Some(i) =
                        existing.or_else(|| self.contacts.iter().position(Option::is_none))
                {
                    let at = 33 + i * 4;
                    if existing.is_none() {
                        self.tracking = self.tracking.wrapping_add(1) & 0x7f;
                        if self.input[33 + (1 - i) * 4] == self.tracking {
                            self.tracking = self.tracking.wrapping_add(1) & 0x7f;
                        }
                        self.input[at] = self.tracking;
                        self.contacts[i] = Some(key);
                    }
                    let x = if self.dual_touch {
                        (x.clamp(0., 1.) + f32::from(touchpad)) * 0.5
                    } else {
                        x.clamp(0., 1.)
                    };
                    let x = (x * 1919.) as u16;
                    let y = (y.clamp(0., 1.) * 1079.) as u16;
                    self.input[at + 1..at + 4].copy_from_slice(&[
                        x as u8,
                        ((x >> 8) | (y << 4)) as u8,
                        (y >> 4) as u8,
                    ]);
                    return true;
                }
                false
            }
            Event::Battery { state, percent, .. } => {
                if percent <= 100 {
                    self.input[53] = ((u16::from(percent) * 10 + 50) / 100) as u8;
                }
                self.input[53] &= 15;
                self.input[53] |= match state {
                    3 | 4 => 0x10,
                    5 => 0x20,
                    _ => 0,
                };
                true
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct FeedbackDecoder {
    rumble: Option<[u8; 4]>,
    rgb: Option<[u8; 3]>,
    triggers: [Option<[u8; 11]>; 2],
}

impl FeedbackDecoder {
    fn reset(&mut self) {
        self.rumble = None;
        self.rgb = None;
        self.triggers = [None; 2];
    }

    fn decode(&mut self, kind: PadKind, raw: &[u8], out: &mut Vec<(u16, Vec<u8>)>) {
        match kind {
            PadKind::DualSense | PadKind::DualSenseEdge => self.decode_dualsense(raw, out),
            PadKind::SteamDeck => self.decode_deck(raw, out),
        }
    }

    fn decode_dualsense(&mut self, bytes: &[u8], out: &mut Vec<(u16, Vec<u8>)>) {
        if !(48..=64).contains(&bytes.len()) || bytes[0] != 0x02 {
            return;
        }
        let unflagged_stop = bytes[1] == 0
            && bytes[2] == 0
            && bytes[39] == 0
            && bytes[3] == 0
            && bytes[4] == 0
            && self.rumble.is_some_and(|m| m != [0; 4]);
        let haptics_deselect = (bytes[1] & 2 != 0)
            && (bytes[1] & 1 == 0)
            && (bytes[39] & 4 == 0)
            && self.rumble.is_some_and(|m| m != [0; 4]);
        if bytes[1] & 1 != 0 || bytes[39] & 4 != 0 || unflagged_stop {
            let motors = [0, bytes[4], 0, bytes[3]];
            if self.rumble.replace(motors) != Some(motors) {
                out.push((0x010b, motors.to_vec()));
            }
        } else if haptics_deselect {
            let motors = [0; 4];
            if self.rumble.replace(motors) != Some(motors) {
                out.push((0x010b, motors.to_vec()));
            }
        }
        if bytes[2] & 4 != 0 {
            let rgb = [bytes[45], bytes[46], bytes[47]];
            if self.rgb.replace(rgb) != Some(rgb) {
                out.push((0x5502, rgb.to_vec()));
            }
        }
        let mut trigger_flags = 0u8;
        for (i, flag, offset) in [(0, 8u8, 22usize), (1, 4u8, 11usize)] {
            if bytes[1] & flag != 0 {
                let effect: [u8; 11] = bytes[offset..offset + 11].try_into().unwrap();
                if self.triggers[i].replace(effect) != Some(effect) {
                    trigger_flags |= flag;
                }
            }
        }
        if trigger_flags != 0 {
            let [left, right] = self.triggers.map(|t| t.unwrap_or([0; 11]));
            let mut data = Vec::with_capacity(23);
            data.extend_from_slice(&[trigger_flags, left[0], right[0]]);
            data.extend_from_slice(&left[1..]);
            data.extend_from_slice(&right[1..]);
            out.push((0x5503, data));
        }
    }

    fn decode_deck(&mut self, bytes: &[u8], out: &mut Vec<(u16, Vec<u8>)>) {
        let body = if bytes.first() == Some(&0x00) && bytes.len() > 1 {
            &bytes[1..]
        } else {
            bytes
        };
        if body.first() == Some(&0xEB) && body.len() >= 9 {
            let motors = [body[5], body[6], body[7], body[8]];
            if self.rumble.replace(motors) != Some(motors) {
                out.push((0x010b, motors.to_vec()));
            }
        }
    }
}

// ================================================================================================
// Real Windows Transport: SwDeviceCreate + Read-Only Mailbox + Challenge Proof + PadShm
//
// Security boundary note (v1): Rubylight runs as `LocalSystem` in session 0 and targets single-
// seat desktop streaming. `SwDeviceCreate` devnodes are not per-session fenced in v1; multi-user
// session isolation is out of scope for v1 and tracked separately.
// ================================================================================================

#[cfg(windows)]
mod win_transport {
    use super::VhidTransport;
    use anyhow::{Context, Result, anyhow, bail};
    use rubylight_vgamepad_proto::vhid_pad::{
        BOOT_MAGIC, ChannelProof, DECK_PROOF_CMD, HID_FEATURE_REPORT_CHANNEL_PROOF,
        HeartbeatMonitor, MAILBOX_SUFFIX_PROPKEY_GUID, MAILBOX_SUFFIX_PROPKEY_PID,
        MAX_PROOF_ATTEMPTS, OUT_RING_LEN, PAD_BOOTSTRAP_SIZE, PAD_MAGIC, PAD_SHM_SIZE, PadKind,
        VHID_PROTO_VERSION, clamp_report_len, encode_suffix_hex, format_mailbox_name, offsets,
    };
    use std::{
        ffi::c_void,
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence},
        },
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Devices::{
                DeviceAndDriverInstallation::{
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Child, CM_Get_Device_IDW,
                    CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
                    CM_Get_Sibling, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
                },
                Enumeration::Pnp::{
                    HSWDEVICE, SW_DEVICE_CREATE_INFO, SWDeviceCapabilitiesDriverRequired,
                    SWDeviceCapabilitiesRemovable, SWDeviceCapabilitiesSilentInstall,
                    SwDeviceClose, SwDeviceCreate,
                },
                HumanInterfaceDevice::{
                    GUID_DEVINTERFACE_HID, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetFeature,
                    HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps, PHIDP_PREPARSED_DATA,
                },
                Properties::{
                    DEVPKEY_Device_LocationInfo, DEVPKEY_Device_NoConnectSound,
                    DEVPROP_STORE_SYSTEM, DEVPROP_TRUE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_STRING,
                    DEVPROPCOMPKEY, DEVPROPERTY,
                },
            },
            Foundation::{
                DEVPROPKEY, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ALREADY_EXISTS,
                GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree, SetLastError,
                WAIT_TIMEOUT, WIN32_ERROR,
            },
            Security::{
                Authorization::{
                    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                },
                GetTokenInformation, IsWellKnownSid, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
                TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalServiceSid,
            },
            Storage::FileSystem::{
                CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
                OPEN_EXISTING,
            },
            System::{
                Com::CoCreateGuid,
                Memory::{
                    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS,
                    MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
                },
                Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW},
                SystemInformation::GetSystemWindowsDirectoryW,
                Threading::{
                    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE,
                    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                    QueryFullProcessImageNameW, WaitForSingleObject,
                },
            },
        },
        core::{BOOL, GUID, HRESULT, HSTRING, PCWSTR, PWSTR, w},
    };

    // 5 s covers cold first-time PnP bind after an INF install or upgrade (~2.6 s seen in VM).
    const ATTACH_TIMEOUT: Duration = Duration::from_secs(5);
    const MAX_TOKEN_USER_BYTES: usize = 4096;
    const MAX_FEATURE_REPORT_BYTES: usize = 4096;
    static PRESENT_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    static NEXT_HANDLE_SEQ: AtomicU32 = AtomicU32::new(1);

    pub(super) fn driver_present_cached() -> bool {
        const TTL: Duration = Duration::from_secs(10);
        let mut cache = PRESENT_CACHE.lock().unwrap();
        if let Some((at, present)) = *cache
            && at.elapsed() < TTL
        {
            return present;
        }
        // Check DriverDatabase only so a leftover WUDF\Services key after partial uninstall
        // cannot false-positive.
        let present = reg_key_exists(r"SYSTEM\DriverDatabase\DeviceIds\rl_dualsense");
        *cache = Some((Instant::now(), present));
        present
    }

    fn reg_key_exists(subkey: &str) -> bool {
        let wide = wide_z(subkey);
        let mut key = HKEY::default();
        // SAFETY: read-only HKLM lookup; closes `key` immediately on success.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wide.as_ptr()),
                Some(0),
                KEY_READ,
                &mut key,
            )
        };
        if status.0 == 0 {
            // SAFETY: `key` was opened above.
            let _ = unsafe { RegCloseKey(key) };
            true
        } else {
            false
        }
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn random_16_nonzero() -> Result<[u8; 16]> {
        for _ in 0..4 {
            // SAFETY: CoCreateGuid uses the OS CSPRNG.
            let bytes = unsafe { CoCreateGuid()? }.to_u128().to_be_bytes();
            if bytes.iter().any(|&b| b != 0) {
                return Ok(bytes);
            }
        }
        bail!("OS RNG returned zero challenge")
    }

    struct OwnedSd(PSECURITY_DESCRIPTOR);
    impl Drop for OwnedSd {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
                let _ = unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
            }
        }
    }

    fn parse_sddl(sddl: &str) -> Result<OwnedSd> {
        let wide = wide_z(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is NUL-terminated; `sd` is owned by `OwnedSd` on success.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
        }
        Ok(OwnedSd(sd))
    }

    struct MappedSection {
        handle: OwnedHandle,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        len: usize,
    }
    // SAFETY: Win32 section handle and mapped view are process-wide and uniquely owned here.
    unsafe impl Send for MappedSection {}

    impl MappedSection {
        fn create_unnamed(size: usize) -> Result<Self> {
            let sd = parse_sddl("D:P(A;;GA;;;SY)")?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0.0,
                bInheritHandle: BOOL(0),
            };
            Self::create_inner(&sa, PCWSTR::null(), size, false)
        }

        fn create_named_fresh_readonly_ls(name: &str, size: usize) -> Result<Self> {
            // Read-only for LocalService (`WUDFHost.exe`); full access exclusively for LocalSystem.
            let sd = parse_sddl("D:P(A;;GA;;;SY)(A;;GR;;;LS)")?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0.0,
                bInheritHandle: BOOL(0),
            };
            let wide = wide_z(name);
            Self::create_inner(&sa, PCWSTR(wide.as_ptr()), size, true)
        }

        fn create_inner(
            sa: &SECURITY_ATTRIBUTES,
            name: PCWSTR,
            size: usize,
            must_be_new: bool,
        ) -> Result<Self> {
            // SAFETY: clear thread error before CreateFileMappingW so ERROR_ALREADY_EXISTS is exact.
            unsafe { SetLastError(WIN32_ERROR(0)) };
            // SAFETY: valid SECURITY_ATTRIBUTES and optional NUL-terminated name.
            let raw = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    Some(sa),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    name,
                )?
            };
            // SAFETY: immediately read before any other Win32 call.
            let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            // SAFETY: `raw` is uniquely owned by this function.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
            if must_be_new && existed {
                bail!("bootstrap mailbox already exists (squat or collision refused)");
            }
            // SAFETY: `raw` is valid and stays alive while `handle` lives.
            let view = unsafe { MapViewOfFile(raw, FILE_MAP_ALL_ACCESS, 0, 0, size) };
            if view.Value.is_null() {
                bail!("MapViewOfFile failed");
            }
            // SAFETY: newly created pagefile-backed RW view of `size` bytes.
            unsafe { core::ptr::write_bytes(view.Value.cast::<u8>(), 0, size) };
            Ok(Self {
                handle,
                view,
                len: size,
            })
        }

        fn raw_handle(&self) -> HANDLE {
            HANDLE(self.handle.as_raw_handle())
        }

        fn base(&self) -> *mut u8 {
            self.view.Value.cast()
        }

        fn atomic_u8(&self, off: usize) -> &AtomicU8 {
            assert!(off < self.len);
            // SAFETY: `off < self.len` inside the live mapping.
            unsafe { &*self.base().add(off).cast::<AtomicU8>() }
        }

        fn atomic_u32(&self, off: usize) -> &AtomicU32 {
            assert!(off + 4 <= self.len && off.is_multiple_of(4));
            // SAFETY: page-aligned base + 4-aligned offset inside `self.len`.
            unsafe { &*self.base().add(off).cast::<AtomicU32>() }
        }

        fn atomic_u64(&self, off: usize) -> &AtomicU64 {
            assert!(off + 8 <= self.len && off.is_multiple_of(8));
            // SAFETY: page-aligned base + 8-aligned offset inside `self.len`.
            unsafe { &*self.base().add(off).cast::<AtomicU64>() }
        }

        fn write_bytes(&self, off: usize, src: &[u8]) {
            assert!(off + src.len() <= self.len);
            for (i, &b) in src.iter().enumerate() {
                self.atomic_u8(off + i).store(b, Ordering::Relaxed);
            }
        }

        fn read_bytes(&self, off: usize, dst: &mut [u8]) {
            assert!(off + dst.len() <= self.len);
            for (i, b) in dst.iter_mut().enumerate() {
                *b = self.atomic_u8(off + i).load(Ordering::Relaxed);
            }
        }
    }

    impl Drop for MappedSection {
        fn drop(&mut self) {
            // SAFETY: unmap view before `handle` drops.
            let _ = unsafe { UnmapViewOfFile(self.view) };
        }
    }

    type CreatedState = Mutex<Option<windows::core::Result<String>>>;

    struct SwDeviceGuard {
        device: HSWDEVICE,
        created: Arc<CreatedState>,
    }
    // SAFETY: `HSWDEVICE` is uniquely owned and closed synchronously on `Drop`.
    unsafe impl Send for SwDeviceGuard {}

    impl SwDeviceGuard {
        fn create(kind: PadKind, slot: u8, suffix_hex: &str) -> Result<Self> {
            // Stable deterministic instance ID per `(kind, slot)` so reconnecting reuses the
            // same PnP devnode instead of leaking ghost `SWD\RubylightVhid\*` registry entries.
            let instance_id = wide_z(&format!("{}_{slot}", kind.instance_prefix()));
            let hwids = wide_z(&format!("{}\0", kind.hwid()));
            let compat = wide_z(&format!("{}\0", kind.compatible_id()));
            let desc = wide_z(kind.product());
            let location = wide_z(&format!("RubylightVhidPad:{slot}"));
            let suffix_wide = wide_z(suffix_hex);
            let container = GUID::from_u128(kind.container_id(slot));

            let caps = (SWDeviceCapabilitiesRemovable.0
                | SWDeviceCapabilitiesSilentInstall.0
                | SWDeviceCapabilitiesDriverRequired.0) as u32;
            let info = SW_DEVICE_CREATE_INFO {
                cbSize: size_of::<SW_DEVICE_CREATE_INFO>() as u32,
                pszInstanceId: PCWSTR(instance_id.as_ptr()),
                pszzHardwareIds: PCWSTR(hwids.as_ptr()),
                pszzCompatibleIds: PCWSTR(compat.as_ptr()),
                pContainerId: &container,
                CapabilityFlags: caps,
                pszDeviceDescription: PCWSTR(desc.as_ptr()),
                ..Default::default()
            };

            let yes = DEVPROP_TRUE;
            let prop_key = DEVPROPKEY {
                fmtid: GUID::from_u128(MAILBOX_SUFFIX_PROPKEY_GUID),
                pid: MAILBOX_SUFFIX_PROPKEY_PID,
            };
            let props = [
                DEVPROPERTY {
                    CompKey: DEVPROPCOMPKEY {
                        Key: DEVPKEY_Device_NoConnectSound,
                        Store: DEVPROP_STORE_SYSTEM,
                        LocaleName: PCWSTR::null(),
                    },
                    Type: DEVPROP_TYPE_BOOLEAN,
                    BufferSize: size_of::<windows::Win32::Devices::Properties::DEVPROP_BOOLEAN>()
                        as u32,
                    Buffer: (&raw const yes).cast_mut().cast(),
                },
                DEVPROPERTY {
                    CompKey: DEVPROPCOMPKEY {
                        Key: DEVPKEY_Device_LocationInfo,
                        Store: DEVPROP_STORE_SYSTEM,
                        LocaleName: PCWSTR::null(),
                    },
                    Type: DEVPROP_TYPE_STRING,
                    BufferSize: (location.len() * 2) as u32,
                    Buffer: location.as_ptr().cast_mut().cast(),
                },
                DEVPROPERTY {
                    CompKey: DEVPROPCOMPKEY {
                        Key: prop_key,
                        Store: DEVPROP_STORE_SYSTEM,
                        LocaleName: PCWSTR::null(),
                    },
                    Type: DEVPROP_TYPE_STRING,
                    BufferSize: (suffix_wide.len() * 2) as u32,
                    Buffer: suffix_wide.as_ptr().cast_mut().cast(),
                },
            ];

            let created = Arc::new(CreatedState::default());
            let ctx = Arc::into_raw(Arc::clone(&created));
            // SAFETY: all pointers inside `info` and `props` outlive `SwDeviceCreate`; `ctx` is
            // reclaimed once in `on_sw_created` or immediately on error.
            let res = unsafe {
                SwDeviceCreate(
                    w!("RubylightVhid"),
                    w!("HTREE\\ROOT\\0"),
                    &info,
                    Some(&props),
                    Some(on_sw_created),
                    Some(ctx.cast()),
                )
            };
            match res {
                Ok(device) => Ok(Self { device, created }),
                Err(e) => {
                    // SAFETY: no callback will fire after a failed `SwDeviceCreate`.
                    drop(unsafe { Arc::from_raw(ctx) });
                    Err(e).context("SwDeviceCreate failed for rubylight_vhid")
                }
            }
        }

        fn wait_instance(&self, deadline: Instant, cancel: &AtomicBool) -> Result<String> {
            while Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    bail!("rubylight_vhid SwDeviceCreate cancelled");
                }
                if let Some(res) = self
                    .created
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    return res.context("SwDeviceCreate callback failed");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            bail!("timed out waiting for SwDeviceCreate callback")
        }
    }

    impl Drop for SwDeviceGuard {
        fn drop(&mut self) {
            // SAFETY: synchronously unplugs the ephemeral devnode before sections unmap.
            unsafe { SwDeviceClose(self.device) };
        }
    }

    unsafe extern "system" fn on_sw_created(
        _device: HSWDEVICE,
        result: HRESULT,
        context: *const c_void,
        instance: PCWSTR,
    ) {
        // SAFETY: matches `Arc::into_raw` in `SwDeviceGuard::create`.
        let created = unsafe { Arc::from_raw(context.cast::<CreatedState>()) };
        let value = result.ok().and_then(|()| {
            // SAFETY: on success Windows supplies a NUL-terminated UTF-16 string for this call.
            Ok(unsafe { instance.to_string() }?)
        });
        *created
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
    }

    pub(super) struct WinVhidTransport {
        // Drop order matters: unplug `SwDevice` first, then close mailbox, data section, and
        // process handle.
        _sw: SwDeviceGuard,
        _boot: MappedSection,
        data: MappedSection,
        wudf_proc: OwnedHandle,
        kind: PadKind,
        input_gen: u32,
        ring_tail: u32,
        heartbeat: HeartbeatMonitor,
        last_poll_at: Instant,
    }

    fn stamp_challenge(boot: &MappedSection, seq: &mut u32, challenge: &[u8; 16]) {
        *seq = seq.wrapping_add(1) | 1;
        boot.atomic_u32(offsets::BOOT_CHALLENGE_SEQ)
            .store(*seq, Ordering::Release);
        fence(Ordering::Release);
        boot.write_bytes(offsets::BOOT_PROOF_CHALLENGE, challenge);
        fence(Ordering::Release);
        *seq = seq.wrapping_add(1);
        boot.atomic_u32(offsets::BOOT_CHALLENGE_SEQ)
            .store(*seq, Ordering::Release);
    }

    impl WinVhidTransport {
        pub(super) fn open(kind: PadKind, slot: u8, cancel: &AtomicBool) -> Result<Self> {
            let suffix_bytes = random_16_nonzero()?;
            let mut challenge = random_16_nonzero()?;
            let suffix_hex_bytes = encode_suffix_hex(&suffix_bytes);
            let suffix_hex = core::str::from_utf8(&suffix_hex_bytes)
                .expect("hex is ASCII")
                .to_owned();
            let mailbox_bytes = format_mailbox_name(&suffix_bytes);
            let mailbox = core::str::from_utf8(&mailbox_bytes)
                .expect("mailbox is ASCII")
                .to_owned();

            let data = MappedSection::create_unnamed(PAD_SHM_SIZE)?;
            data.write_bytes(offsets::SHM_INPUT, kind.neutral_report());
            data.atomic_u8(offsets::SHM_DEVICE_TYPE)
                .store(kind.devtype(), Ordering::Relaxed);
            data.atomic_u32(offsets::SHM_PAD_INDEX)
                .store(u32::from(slot), Ordering::Relaxed);
            data.atomic_u32(offsets::SHM_OUT_RING_LEN)
                .store(OUT_RING_LEN, Ordering::Relaxed);
            data.atomic_u32(offsets::SHM_MAGIC)
                .store(PAD_MAGIC, Ordering::Release);

            // Create read-only-for-LocalService mailbox and stamp challenge BEFORE SwDeviceCreate.
            let boot = MappedSection::create_named_fresh_readonly_ls(&mailbox, PAD_BOOTSTRAP_SIZE)?;
            boot.atomic_u32(offsets::BOOT_HOST_PROTO)
                .store(VHID_PROTO_VERSION, Ordering::Relaxed);
            let mut challenge_seq = 0u32;
            stamp_challenge(&boot, &mut challenge_seq, &challenge);
            fence(Ordering::Release);
            boot.atomic_u32(offsets::BOOT_MAGIC)
                .store(BOOT_MAGIC, Ordering::Release);

            let deadline = Instant::now() + ATTACH_TIMEOUT;
            let sw = SwDeviceGuard::create(kind, slot, &suffix_hex)?;
            let instance_id = sw.wait_instance(deadline, cancel)?;

            // Authenticate via mailbox challenge-response over HID feature reports (rotating to a
            // fresh 128-bit challenge up to MAX_PROOF_ATTEMPTS if a rival GET raced in between).
            let wudf_pid = wait_channel_proof(
                &boot,
                &mut challenge_seq,
                &mut challenge,
                &instance_id,
                kind,
                u32::from(slot),
                deadline,
                cancel,
            )?;

            // Single OpenProcess with exact `%SystemRoot%\System32\WUDFHost.exe` + LocalService
            // SID verification; reuse this exact handle for DuplicateHandle and liveness checks.
            let wudf_proc = open_verified_wudfhost(wudf_pid)?;
            let dup_handle =
                duplicate_into_handle(data.raw_handle(), HANDLE(wudf_proc.as_raw_handle()))?;

            let seq = NEXT_HANDLE_SEQ.fetch_add(1, Ordering::AcqRel).max(1);
            boot.atomic_u64(offsets::BOOT_DATA_HANDLE)
                .store(dup_handle, Ordering::Relaxed);
            boot.atomic_u32(offsets::BOOT_HANDLE_PID)
                .store(wudf_pid, Ordering::Relaxed);
            fence(Ordering::Release);
            boot.atomic_u32(offsets::BOOT_HANDLE_SEQ)
                .store(seq, Ordering::Release);

            while Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    bail!("rubylight_vhid adoption wait cancelled");
                }
                if data
                    .atomic_u32(offsets::SHM_DRIVER_PROTO)
                    .load(Ordering::Acquire)
                    == VHID_PROTO_VERSION
                {
                    let hb = data
                        .atomic_u32(offsets::SHM_DRIVER_HEARTBEAT)
                        .load(Ordering::Acquire);
                    return Ok(Self {
                        _sw: sw,
                        _boot: boot,
                        data,
                        wudf_proc,
                        kind,
                        input_gen: 0,
                        ring_tail: 0,
                        heartbeat: HeartbeatMonitor::new(hb),
                        last_poll_at: Instant::now(),
                    });
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            bail!("rubylight_vhid driver did not adopt PadShm within timeout")
        }
    }

    impl VhidTransport for WinVhidTransport {
        fn kind(&self) -> PadKind {
            self.kind
        }

        fn publish_input(&mut self, report: &[u8; 64]) {
            self.input_gen = self.input_gen.wrapping_add(1) | 1;
            self.data
                .atomic_u32(offsets::SHM_INPUT_GEN)
                .store(self.input_gen, Ordering::Release);
            fence(Ordering::Release);
            self.data.write_bytes(offsets::SHM_INPUT, report);
            fence(Ordering::Release);
            self.input_gen = self.input_gen.wrapping_add(1);
            self.data
                .atomic_u32(offsets::SHM_INPUT_GEN)
                .store(self.input_gen, Ordering::Release);
        }

        fn poll_outputs(&mut self, on_report: &mut dyn FnMut(&[u8])) -> Result<bool> {
            let head = self
                .data
                .atomic_u32(offsets::SHM_RING_HEAD)
                .load(Ordering::Acquire);
            let ring_len = self
                .data
                .atomic_u32(offsets::SHM_OUT_RING_LEN)
                .load(Ordering::Acquire);
            if ring_len == 0 || ring_len > OUT_RING_LEN {
                return Ok(false);
            }
            let unread = head.wrapping_sub(self.ring_tail);
            if unread == 0 {
                return Ok(false);
            }
            let mut overflow = false;
            if unread > ring_len {
                overflow = true;
                self.ring_tail = head.wrapping_sub(ring_len);
            }
            let mut buf = [0u8; 64];
            while self.ring_tail != head {
                let slot_seq = self.ring_tail;
                let slot_idx = (slot_seq % ring_len) as usize;
                let off = offsets::SHM_OUT_RING + slot_idx * offsets::OUT_SLOT_SIZE;
                let len =
                    clamp_report_len(self.data.atomic_u32(off).load(Ordering::Acquire) as usize);
                if len > 0 {
                    self.data.read_bytes(off + 4, &mut buf[..len]);
                }
                fence(Ordering::Acquire);
                let head_after = self
                    .data
                    .atomic_u32(offsets::SHM_RING_HEAD)
                    .load(Ordering::Acquire);
                if head_after.wrapping_sub(slot_seq) > ring_len {
                    // Writer lapped this slot while we read it: skip torn slot and catch up.
                    overflow = true;
                    self.ring_tail = head_after.wrapping_sub(ring_len);
                    break;
                }
                if len > 0 {
                    on_report(&buf[..len]);
                }
                self.ring_tail = slot_seq.wrapping_add(1);
            }
            Ok(overflow)
        }

        fn is_alive(&mut self) -> bool {
            // 1. Detect immediate `WUDFHost.exe` crash or termination via retained process handle.
            // SAFETY: `self.wudf_proc` was opened with `PROCESS_SYNCHRONIZE` and stays live.
            if unsafe { WaitForSingleObject(HANDLE(self.wudf_proc.as_raw_handle()), 0) }
                != WAIT_TIMEOUT
            {
                return false;
            }
            // 2. Verify driver protocol stamp and sleep-safe heartbeat progress.
            if self
                .data
                .atomic_u32(offsets::SHM_DRIVER_PROTO)
                .load(Ordering::Acquire)
                != VHID_PROTO_VERSION
            {
                return false;
            }
            let now = Instant::now();
            let poll_gap_ms = now.saturating_duration_since(self.last_poll_at).as_millis() as u64;
            self.last_poll_at = now;
            let hb = self
                .data
                .atomic_u32(offsets::SHM_DRIVER_HEARTBEAT)
                .load(Ordering::Acquire);
            self.heartbeat.observe(hb, poll_gap_ms)
        }
    }

    enum ProofAttempt {
        Proved(u32),
        /// `SET_FEATURE` armed proof on a live HID interface, but `GET_FEATURE` missed (e.g.
        /// Steam raced on an unnumbered Steam Deck handle when `WDFFILEOBJECT` was stripped).
        MissedAfterArm(anyhow::Error),
        /// HID interface not enumerated/ready yet or `SET_FEATURE` rejected.
        NotReady(anyhow::Error),
    }

    #[allow(clippy::too_many_arguments)]
    fn wait_channel_proof(
        boot: &MappedSection,
        challenge_seq: &mut u32,
        challenge: &mut [u8; 16],
        instance_id: &str,
        kind: PadKind,
        expect_slot: u32,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<u32> {
        let mut last_err = anyhow!("no HID child interface enumerated yet");
        let mut armed_misses = 0u32;
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                bail!("rubylight_vhid channel proof cancelled");
            }
            match query_channel_proof(instance_id, kind, expect_slot, challenge) {
                ProofAttempt::Proved(pid) => return Ok(pid),
                ProofAttempt::MissedAfterArm(e) => {
                    armed_misses += 1;
                    last_err = e;
                    if armed_misses >= MAX_PROOF_ATTEMPTS {
                        return Err(last_err.context(format!(
                            "channel proof did not complete after {MAX_PROOF_ATTEMPTS} fresh challenges"
                        )));
                    }
                    // Rotate to a brand-new 128-bit challenge under the mailbox seqlock.
                    *challenge = random_16_nonzero()?;
                    stamp_challenge(boot, challenge_seq, challenge);
                }
                ProofAttempt::NotReady(e) => last_err = e,
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(last_err)
    }

    fn query_channel_proof(
        instance_id: &str,
        kind: PadKind,
        expect_slot: u32,
        challenge: &[u8; 16],
    ) -> ProofAttempt {
        let children = match child_device_ids(instance_id) {
            Ok(c) => c,
            Err(e) => return ProofAttempt::NotReady(e),
        };
        let mut last_miss = None;
        let mut last_err = None;
        for child in &children {
            let paths = match hid_interfaces(child) {
                Ok(p) => p,
                Err(e) => {
                    last_err = Some(e);
                    continue;
                }
            };
            for path in paths {
                match ask_hid_proof(&path, kind, expect_slot, challenge) {
                    ProofAttempt::Proved(pid) => return ProofAttempt::Proved(pid),
                    ProofAttempt::MissedAfterArm(e) => last_miss = Some(e),
                    ProofAttempt::NotReady(e) => last_err = Some(e),
                }
            }
        }
        if let Some(e) = last_miss {
            ProofAttempt::MissedAfterArm(e)
        } else {
            ProofAttempt::NotReady(
                last_err.unwrap_or_else(|| anyhow!("no HID interface answered channel proof")),
            )
        }
    }

    fn ask_hid_proof(
        path: &str,
        kind: PadKind,
        expect_slot: u32,
        challenge: &[u8; 16],
    ) -> ProofAttempt {
        let wide = HSTRING::from(path);
        // SAFETY: zero-access open suffices for `HidD_SetFeature` / `HidD_GetFeature`.
        let raw = match unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        } {
            Ok(h) => h,
            Err(e) => return ProofAttempt::NotReady(e.into()),
        };
        // SAFETY: freshly opened handle uniquely owned here.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        let h = HANDLE(handle.as_raw_handle());
        let raw_len = feature_report_len(h).unwrap_or(64);
        if raw_len > MAX_FEATURE_REPORT_BYTES {
            return ProofAttempt::NotReady(anyhow!(
                "HID FeatureReportByteLength {raw_len} exceeds limit {MAX_FEATURE_REPORT_BYTES}"
            ));
        }

        if kind.is_dualsense_family() {
            let buf_len = raw_len.max(64);
            let mut req = vec![0u8; buf_len];
            req[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
            req[1..17].copy_from_slice(challenge);
            // SAFETY: `h` is live and `req` holds `buf_len` readable bytes.
            if !unsafe { HidD_SetFeature(h, req.as_mut_ptr().cast(), buf_len as u32) } {
                return ProofAttempt::NotReady(anyhow!(
                    "DualSense feature 0x84 SET_FEATURE challenge failed"
                ));
            }
            let mut reply = vec![0u8; buf_len];
            reply[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
            // SAFETY: `h` is live and `reply` holds `buf_len` writable bytes.
            if unsafe { HidD_GetFeature(h, reply.as_mut_ptr().cast(), buf_len as u32) }
                && let Some(proof) = ChannelProof::from_ps_feature_report(&reply)
            {
                return match proof.check(expect_slot) {
                    Ok(pid) => ProofAttempt::Proved(pid),
                    Err(e) => ProofAttempt::MissedAfterArm(anyhow!("{e}")),
                };
            }
            return ProofAttempt::MissedAfterArm(anyhow!(
                "DualSense feature 0x84 GET_FEATURE channel proof failed"
            ));
        }

        let deck_len = raw_len.max(65);
        let mut cmd = vec![0u8; deck_len];
        cmd[1..3].copy_from_slice(&DECK_PROOF_CMD);
        cmd[3..19].copy_from_slice(challenge);
        // SAFETY: `h` is live and `cmd` holds `deck_len` readable bytes.
        if !unsafe { HidD_SetFeature(h, cmd.as_mut_ptr().cast(), deck_len as u32) } {
            return ProofAttempt::NotReady(anyhow!("Steam Deck SET_FEATURE channel proof failed"));
        }
        let mut reply = vec![0u8; deck_len];
        // SAFETY: `h` is live and `reply` holds `deck_len` writable bytes.
        if unsafe { HidD_GetFeature(h, reply.as_mut_ptr().cast(), deck_len as u32) }
            && let Some(proof) = ChannelProof::from_deck_feature_reply(&reply)
        {
            return match proof.check(expect_slot) {
                Ok(pid) => ProofAttempt::Proved(pid),
                Err(e) => ProofAttempt::MissedAfterArm(anyhow!("{e}")),
            };
        }
        ProofAttempt::MissedAfterArm(anyhow!(
            "Steam Deck GET_FEATURE channel proof did not match"
        ))
    }

    fn feature_report_len(h: HANDLE) -> Option<usize> {
        let mut pp = PHIDP_PREPARSED_DATA::default();
        // SAFETY: `h` is live; `pp` is freed immediately below on success.
        if !unsafe { HidD_GetPreparsedData(h, &mut pp) } {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `pp` is valid; `caps` is an initialized out-param.
        let st = unsafe { HidP_GetCaps(pp, &mut caps) };
        // SAFETY: `pp` came from `HidD_GetPreparsedData`.
        let _ = unsafe { HidD_FreePreparsedData(pp) };
        (st.0 >= 0 && caps.FeatureReportByteLength > 0)
            .then_some(caps.FeatureReportByteLength as usize)
    }

    /// Open `pid` once with `QUERY_LIMITED | DUP_HANDLE | SYNCHRONIZE`, verify its exact Win32
    /// image path is `%SystemRoot%\System32\WUDFHost.exe` and its token user is
    /// `NT AUTHORITY\LocalService`, then return the verified handle for duplication and liveness.
    fn open_verified_wudfhost(pid: u32) -> Result<OwnedHandle> {
        // SAFETY: single OpenProcess eliminates PID-reuse TOCTOU before DuplicateHandle.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )?
        };
        // SAFETY: `raw` is a fresh process handle uniquely owned here.
        let proc = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        let h = HANDLE(proc.as_raw_handle());

        // 1. Exact `%SystemRoot%\System32\WUDFHost.exe` path check.
        let mut sys_buf = [0u16; 260];
        // SAFETY: `sys_buf` receives the system Windows directory.
        let sys_len = unsafe { GetSystemWindowsDirectoryW(Some(&mut sys_buf)) } as usize;
        if sys_len == 0 || sys_len >= sys_buf.len() {
            bail!("GetSystemWindowsDirectoryW failed");
        }
        let expected = format!(
            r"{}\system32\wudfhost.exe",
            String::from_utf16_lossy(&sys_buf[..sys_len]).trim_end_matches('\\')
        )
        .to_ascii_lowercase();

        let mut img_buf = [0u16; 512];
        let mut img_len = img_buf.len() as u32;
        // SAFETY: `h` is live and `img_buf` holds `img_len` UTF-16 units.
        unsafe {
            QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(img_buf.as_mut_ptr()),
                &mut img_len,
            )?;
        }
        let actual = String::from_utf16_lossy(&img_buf[..img_len as usize]).to_ascii_lowercase();
        if actual != expected {
            bail!("channel proof PID {pid} image mismatch ({actual} != {expected})");
        }

        // 2. Verify token user SID is `WinLocalServiceSid` (`S-1-5-19`).
        let mut raw_token = HANDLE::default();
        // SAFETY: `h` has `PROCESS_QUERY_LIMITED_INFORMATION`; token closed via OwnedHandle.
        unsafe { OpenProcessToken(h, TOKEN_QUERY, &mut raw_token)? };
        // SAFETY: freshly opened token handle uniquely owned here.
        let token = unsafe { OwnedHandle::from_raw_handle(raw_token.0) };
        let mut tok_len = 0u32;
        // SAFETY: size query for `TokenUser`.
        let _ = unsafe {
            GetTokenInformation(
                HANDLE(token.as_raw_handle()),
                TokenUser,
                None,
                0,
                &mut tok_len,
            )
        };
        let tok_bytes = tok_len as usize;
        if tok_bytes < size_of::<TOKEN_USER>() || tok_bytes > MAX_TOKEN_USER_BYTES {
            bail!("GetTokenInformation(TokenUser) returned invalid length {tok_len}");
        }
        // 8-byte aligned backing storage guarantees valid `&TOKEN_USER` alignment.
        let mut tok_buf = vec![0u64; tok_bytes.div_ceil(size_of::<u64>())];
        let cap_bytes = (tok_buf.len() * size_of::<u64>()) as u32;
        // SAFETY: `tok_buf` is 8-byte aligned and holds `cap_bytes >= tok_len` writable bytes.
        unsafe {
            GetTokenInformation(
                HANDLE(token.as_raw_handle()),
                TokenUser,
                Some(tok_buf.as_mut_ptr().cast()),
                cap_bytes,
                &mut tok_len,
            )?;
        }
        if (tok_len as usize) < size_of::<TOKEN_USER>() || tok_len > cap_bytes {
            bail!("TokenUser buffer length {tok_len} out of bounds");
        }
        // SAFETY: `tok_buf` is `u64`-aligned (`>= align_of::<TOKEN_USER>()`) and populated by OS.
        let user = unsafe { &*tok_buf.as_ptr().cast::<TOKEN_USER>() };
        // SAFETY: `user.User.Sid` points inside `tok_buf`, which outlives this check.
        if !unsafe { IsWellKnownSid(user.User.Sid, WinLocalServiceSid) }.as_bool() {
            bail!("channel proof PID {pid} is not running as LocalService");
        }

        Ok(proc)
    }

    fn duplicate_into_handle(source: HANDLE, target_proc: HANDLE) -> Result<u64> {
        let mut dup = HANDLE::default();
        // SAFETY: duplicates `source` into the verified `target_proc` handle table.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source,
                target_proc,
                &mut dup,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )?;
        }
        Ok(dup.0 as usize as u64)
    }

    fn locate_devnode(instance_id: &str) -> Result<u32> {
        let wide = HSTRING::from(instance_id);
        let mut devinst = 0u32;
        // SAFETY: `wide` is NUL-terminated.
        let cr = unsafe {
            CM_Locate_DevNodeW(
                &mut devinst,
                PCWSTR(wide.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if cr != CR_SUCCESS {
            bail!("CM_Locate_DevNodeW({instance_id}) failed ({})", cr.0);
        }
        Ok(devinst)
    }

    fn child_device_ids(instance_id: &str) -> Result<Vec<String>> {
        let devinst = locate_devnode(instance_id)?;
        let mut out = Vec::new();
        let mut child = 0u32;
        // SAFETY: `devinst` is valid.
        if unsafe { CM_Get_Child(&mut child, devinst, 0) } != CR_SUCCESS {
            return Ok(out);
        }
        loop {
            let mut buf = [0u16; 512];
            // SAFETY: `child` is a valid devnode handle.
            if unsafe { CM_Get_Device_IDW(child, &mut buf, 0) } == CR_SUCCESS {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                out.push(String::from_utf16_lossy(&buf[..end]));
            }
            let mut next = 0u32;
            // SAFETY: `child` is valid.
            if unsafe { CM_Get_Sibling(&mut next, child, 0) } != CR_SUCCESS {
                break;
            }
            child = next;
        }
        Ok(out)
    }

    fn hid_interfaces(device_id: &str) -> Result<Vec<String>> {
        let wide = HSTRING::from(device_id);
        let mut len = 0u32;
        // SAFETY: queries required buffer size for `GUID_DEVINTERFACE_HID`.
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                &GUID_DEVINTERFACE_HID,
                PCWSTR(wide.as_ptr()),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS || len == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` has `len` UTF-16 units as reported above.
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                &GUID_DEVINTERFACE_HID,
                PCWSTR(wide.as_ptr()),
                &mut buf,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS {
            bail!("CM_Get_Device_Interface_ListW failed ({})", cr.0);
        }
        Ok(buf
            .split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect())
    }
}

// ================================================================================================
// Fake Driver Transport (Runs on Linux & Windows Tests Against Real vhid_pad Security Machines)
// ================================================================================================

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use rubylight_vgamepad_proto::vhid_pad::{
        AdoptResult, BOOT_MAGIC, ChannelProof, DECK_PROOF_CMD, FeatureState, GetFeatureAction,
        HID_FEATURE_REPORT_CHANNEL_PROOF, MailboxState, MailboxVerdict, OutputAdmit,
        OutputRateLimiter, OutputRingCursor, PadBootstrap, PadShmBuffer, SectionSecurity,
        SetFeatureAction, VHID_PROTO_VERSION, format_mailbox_name,
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };

    /// Shared handle letting tests inspect inputs, inject game HID writes/features, and trigger
    /// surprise removal on a live [`FakeVhidTransport`].
    pub(crate) struct FakePadControl {
        pub(crate) kind: PadKind,
        pub(crate) slot: u8,
        pub(crate) mailbox: String,
        shm: Mutex<PadShmBuffer>,
        features: Mutex<FeatureState>,
        limiter: Mutex<OutputRateLimiter>,
        alive: AtomicBool,
        clock_us: AtomicU64,
    }

    impl FakePadControl {
        /// Latest 64-byte HID input report read from `PadShm` under its seqlock.
        pub(crate) fn last_input(&self) -> [u8; 64] {
            self.shm
                .lock()
                .unwrap()
                .read_input()
                .expect("seqlock input must be consistent")
        }

        /// Simulate a game calling `WRITE_REPORT` (passes through the real `OutputRateLimiter`
        /// and 56-slot `PadShm` ring).
        pub(crate) fn inject_game_output(&self, raw: &[u8]) {
            let now = self.clock_us.fetch_add(4_000, Ordering::Relaxed);
            let admit = self.limiter.lock().unwrap().admit(now, raw);
            if let OutputAdmit::PublishNow { len, report } = admit {
                self.shm.lock().unwrap().publish_output(&report[..len]);
            }
        }

        /// Simulate a game or Steam calling `SET_FEATURE` after adoption (proof permanently off).
        pub(crate) fn inject_set_feature(&self, raw: &[u8]) -> SetFeatureAction {
            let action = self
                .features
                .lock()
                .unwrap()
                .on_set_feature(0xBEEF, true, None, self.kind, raw);
            if let SetFeatureAction::ForwardToHost { len, report, .. } = action {
                self.inject_game_output(&report[..len]);
            }
            action
        }

        /// Simulate a process calling `GET_FEATURE` after adoption (proof permanently off).
        pub(crate) fn query_get_feature(&self, report_id: u8) -> GetFeatureAction {
            self.features.lock().unwrap().on_get_feature(
                0xCAFE,
                true,
                self.kind,
                report_id,
                self.slot,
                5000 + u32::from(self.slot),
            )
        }

        /// Simulate Windows surprise-removing the `SwDevice` / `WUDFHost` exiting.
        pub(crate) fn simulate_surprise_removal(&self) {
            self.alive.store(false, Ordering::Release);
        }
    }

    /// Scriptable fake `rubylight_vhid` driver factory for host tests.
    #[derive(Default)]
    pub(crate) struct FakeVhidDriver {
        opened: Arc<Mutex<Vec<Arc<FakePadControl>>>>,
        fail_next: Arc<AtomicBool>,
        next_nonce: Arc<AtomicU64>,
    }

    impl FakeVhidDriver {
        pub(crate) fn new() -> Self {
            Self {
                opened: Arc::new(Mutex::new(Vec::new())),
                fail_next: Arc::new(AtomicBool::new(false)),
                next_nonce: Arc::new(AtomicU64::new(1)),
            }
        }

        pub(crate) fn opened(&self) -> Vec<Arc<FakePadControl>> {
            self.opened.lock().unwrap().clone()
        }

        pub(crate) fn opener(&self) -> VhidOpener {
            let opened = Arc::clone(&self.opened);
            let fail_next = Arc::clone(&self.fail_next);
            let next_nonce = Arc::clone(&self.next_nonce);
            Arc::new(move |kind: PadKind, slot: u8, cancel: &AtomicBool| {
                if cancel.load(Ordering::Acquire) {
                    bail!("fake rubylight_vhid attach cancelled");
                }
                if fail_next.swap(false, Ordering::AcqRel) {
                    bail!("simulated rubylight_vhid open failure");
                }
                let nonce = next_nonce.fetch_add(1, Ordering::Relaxed);
                let mut suffix = [0u8; 16];
                suffix[..8].copy_from_slice(&nonce.to_be_bytes());
                suffix[8..16]
                    .copy_from_slice(&(u64::from(slot) ^ 0xA5A5_5A5A_1234_5678).to_be_bytes());
                let mut challenge = [0u8; 16];
                challenge[..8].copy_from_slice(&(nonce ^ 0x55AA_33CC_77EE_1199).to_be_bytes());
                challenge[8..16].copy_from_slice(&(u64::from(slot) | 1).to_le_bytes());

                let mailbox = core::str::from_utf8(&format_mailbox_name(&suffix))
                    .unwrap()
                    .to_owned();
                let wudf_pid = 5000 + u32::from(slot);

                // Run the real challenge-response ChannelProof + MailboxState handshake in-process!
                let mut features = FeatureState::new();
                const HOST_FILE: usize = 0xDEAD_0001;
                let proved_pid = if kind.is_dualsense_family() {
                    let mut req = [0u8; 64];
                    req[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
                    req[1..17].copy_from_slice(&challenge);
                    assert!(matches!(
                        features.on_set_feature(HOST_FILE, false, Some(challenge), kind, &req),
                        SetFeatureAction::ArmedProof { .. }
                    ));
                    match features.on_get_feature(
                        HOST_FILE,
                        false,
                        kind,
                        HID_FEATURE_REPORT_CHANNEL_PROOF,
                        slot,
                        wudf_pid,
                    ) {
                        GetFeatureAction::Reply { reply, .. } => {
                            ChannelProof::from_ps_feature_report(&reply)
                                .and_then(|p| p.check(u32::from(slot)).ok())
                                .ok_or_else(|| anyhow::anyhow!("fake PS proof failed"))?
                        }
                        other => bail!("fake PS proof refused: {other:?}"),
                    }
                } else {
                    let mut cmd = [0u8; 65];
                    cmd[1..3].copy_from_slice(&DECK_PROOF_CMD);
                    cmd[3..19].copy_from_slice(&challenge);
                    assert!(matches!(
                        features.on_set_feature(HOST_FILE, false, Some(challenge), kind, &cmd),
                        SetFeatureAction::ArmedProof { written: 65 }
                    ));
                    match features.on_get_feature(HOST_FILE, false, kind, 0, slot, wudf_pid) {
                        GetFeatureAction::Reply { reply, .. } => {
                            ChannelProof::from_deck_feature_reply(&reply)
                                .and_then(|p| p.check(u32::from(slot)).ok())
                                .ok_or_else(|| anyhow::anyhow!("fake Deck proof failed"))?
                        }
                        other => bail!("fake Deck proof refused: {other:?}"),
                    }
                };

                let mut shm = PadShmBuffer::new();
                shm.stamp_host(kind, slot);
                let boot = PadBootstrap {
                    magic: BOOT_MAGIC,
                    host_proto: VHID_PROTO_VERSION,
                    data_handle: 0x1000 + u64::from(slot),
                    handle_pid: proved_pid,
                    handle_seq: 1,
                    proof_challenge: challenge,
                    challenge_seq: 2,
                    _reserved: 0,
                };
                let mut mbox = MailboxState::new(u32::from(slot), proved_pid);
                assert!(matches!(
                    mbox.evaluate(&boot),
                    MailboxVerdict::InspectHandle { .. }
                ));
                let verdict = mbox
                    .verify_and_adopt(1, SectionSecurity::LocalSystemOnly, || Some(shm.header()));
                assert_eq!(verdict, AdoptResult::Adopted);
                assert!(verdict.should_close_handle());
                shm.stamp_driver_alive();

                let ctrl = Arc::new(FakePadControl {
                    kind,
                    slot,
                    mailbox,
                    shm: Mutex::new(shm),
                    features: Mutex::new(features),
                    limiter: Mutex::new(OutputRateLimiter::new()),
                    alive: AtomicBool::new(true),
                    clock_us: AtomicU64::new(0),
                });
                opened.lock().unwrap().push(Arc::clone(&ctrl));
                Ok(Box::new(FakeVhidTransport {
                    ctrl,
                    cursor: OutputRingCursor::new(),
                }))
            })
        }
    }

    pub(crate) struct FakeVhidTransport {
        ctrl: Arc<FakePadControl>,
        cursor: OutputRingCursor,
    }

    impl VhidTransport for FakeVhidTransport {
        fn kind(&self) -> PadKind {
            self.ctrl.kind
        }

        fn publish_input(&mut self, report: &[u8; 64]) {
            self.ctrl.shm.lock().unwrap().publish_input(report);
        }

        fn poll_outputs(&mut self, on_report: &mut dyn FnMut(&[u8])) -> Result<bool> {
            if !self.is_alive() {
                bail!("fake rubylight_vhid surprise removed");
            }
            let shm = self.ctrl.shm.lock().unwrap();
            Ok(self.cursor.drain_slice(&shm.bytes, on_report))
        }

        fn is_alive(&mut self) -> bool {
            self.ctrl.alive.load(Ordering::Acquire)
        }
    }
}
