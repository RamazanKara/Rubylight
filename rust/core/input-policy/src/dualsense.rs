// SPDX-License-Identifier: GPL-3.0-only
//! A composite USB DualSense: HID controls plus its matching USB audio device.
//! Adapted for Rubylight on 2026-10-13 from Nonary/Vibepollo 8b3ea1c4
//! (GPL-3.0-or-later) and Chase Payne's libvirtualgamepad 9edbce11 (MIT).
//! Descriptor and calibration notices are retained in descriptors.rs.
//! Updated 2027-01-01 to convert actuator audio for ordinary rumble controllers.
//! Updated 2027-01-02 to align USB status, declared feature reports, 0x20/0x22,
//! HostTimestamp/DeviceTimeStamp, and output/feature/audio diagnostics with a real
//! wired DualSense (RL#601).
use crate::{
    controller_audio, haptics,
    input::Input,
    usbip::{Device, Setup, UsbDevice},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
mod descriptors;
mod rumble;
use descriptors::*;

pub const REPORT_PERIOD: Duration = Duration::from_millis(4);
/// Idle gap without ISO OUT packets after which a partial `< 240`-frame audio
/// tail is flushed with fade-out instead of stranding or expiring.
pub const TAIL_IDLE: Duration = Duration::from_millis(16);
/// Upper age bound for flushing an idle tail: past this (e.g. after a driver stall or resume),
/// discard the orphaned fragment instead of re-stamping it as fresh audio.
pub const TAIL_MAX_AGE: Duration = Duration::from_millis(56);
/// USB input report status[1] bits on a wired DualSense with no 3.5 mm jack:
/// bit 3 (`PluggedUsbData`, `0x08`) | bit 4 (`PluggedUsbPower`, `0x10`).
const USB_STATUS_PLUGGED: u8 = 0x18;
/// Minimum interval between periodic HID output / USB audio diagnostic summaries.
const OUTPUT_DIAG_INTERVAL: Duration = Duration::from_secs(5);
static SEQUENCES: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
static SPEAKER_SEQUENCES: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];

/// Bounded diagnostic summary of HID output report 0x02 mode flags, non-core
/// feature reads/writes, and USB ISO OUT speaker/actuator levels (no personal data).
#[derive(Default)]
struct OutputDiag {
    reports: u32,
    flag0: u8,
    flag1: u8,
    flag2: u8,
    audio_ctl: u8,
    audio_ctl2: u8,
    power_save: u8,
    rumble_left_peak: u8,
    rumble_right_peak: u8,
    iso_frames: u32,
    speaker_peak: u16,
    actuator_peak: u16,
    last_mode: Option<[u8; 4]>,
    mode_burst: u8,
    last_logged: Option<Instant>,
    feature_gets_logged: [u64; 4],
    feature_sets_logged: [u64; 4],
}

impl OutputDiag {
    fn reset(&mut self) {
        self.reports = 0;
        self.audio_ctl = 0;
        self.audio_ctl2 = 0;
        self.power_save = 0;
        self.rumble_left_peak = 0;
        self.rumble_right_peak = 0;
        self.iso_frames = 0;
        self.speaker_peak = 0;
        self.actuator_peak = 0;
        self.last_mode = None;
        self.mode_burst = 0;
        self.last_logged = None;
    }

    fn record_output(&mut self, controller: u16, bytes: &[u8], now: Instant) {
        self.reports = self.reports.saturating_add(1);
        self.flag0 = bytes[1];
        self.flag1 = bytes[2];
        self.flag2 = bytes[39];
        if bytes[1] & 0x80 != 0 {
            self.audio_ctl = bytes[8];
        }
        if bytes[2] & 0x80 != 0 {
            self.audio_ctl2 = bytes[38];
        }
        if bytes[2] & 0x02 != 0 {
            self.power_save = bytes[10];
        }
        self.rumble_left_peak = self.rumble_left_peak.max(bytes[4]);
        self.rumble_right_peak = self.rumble_right_peak.max(bytes[3]);
        // Vibration/haptics mode bits: compatible vibration, haptics select,
        // improved compatible vibration, haptic power-save/mute, audio output path.
        let mode = [
            bytes[1] & 0x03,
            bytes[39] & 0x04,
            self.power_save & 0x84,
            self.audio_ctl & 0x30,
        ];
        let interval_elapsed = self
            .last_logged
            .is_none_or(|at| now.saturating_duration_since(at) >= OUTPUT_DIAG_INTERVAL);
        let mode_changed = self.last_mode != Some(mode);
        if mode_changed {
            self.last_mode = Some(mode);
        }
        if interval_elapsed || (mode_changed && self.mode_burst < 8) {
            if interval_elapsed {
                self.mode_burst = 0;
            } else {
                self.mode_burst = self.mode_burst.saturating_add(1);
            }
            self.emit(controller, now);
        }
    }

    fn record_iso(&mut self, controller: u16, frames: &[[u8; 8]], now: Instant) {
        if frames.is_empty() {
            return;
        }
        self.iso_frames = self.iso_frames.saturating_add(frames.len() as u32);
        for frame in frames {
            let s0 = i16::from_le_bytes([frame[0], frame[1]]).unsigned_abs();
            let s1 = i16::from_le_bytes([frame[2], frame[3]]).unsigned_abs();
            let a0 = i16::from_le_bytes([frame[4], frame[5]]).unsigned_abs();
            let a1 = i16::from_le_bytes([frame[6], frame[7]]).unsigned_abs();
            self.speaker_peak = self.speaker_peak.max(s0).max(s1);
            self.actuator_peak = self.actuator_peak.max(a0).max(a1);
        }
        match self.last_logged {
            None => self.last_logged = Some(now),
            Some(at) if now.saturating_duration_since(at) >= OUTPUT_DIAG_INTERVAL => {
                self.emit(controller, now);
            }
            Some(_) => {}
        }
    }

    fn note_feature_get(&mut self, controller: u16, id: u8, length: Option<usize>) {
        // Core read-only reports are fetched by Windows/SDL/every game on startup.
        if matches!(id, 0x05 | 0x09 | 0x20 | 0x22 | 0x85) {
            return;
        }
        let word = usize::from(id >> 6);
        let bit = 1u64 << (id & 63);
        if self.feature_gets_logged[word] & bit == 0 {
            self.feature_gets_logged[word] |= bit;
            let (outcome, bytes) = match length {
                Some(len) => ("stubbed", len),
                None => ("stalled", 0),
            };
            tracing::info!(
                controller,
                report = format_args!("{id:#04x}"),
                outcome,
                bytes,
                "DualSense HID feature get"
            );
        }
    }

    fn note_feature_set(&mut self, controller: u16, id: u8, bytes: usize, accepted: bool) {
        let word = usize::from(id >> 6);
        let bit = 1u64 << (id & 63);
        if self.feature_sets_logged[word] & bit == 0 {
            self.feature_sets_logged[word] |= bit;
            tracing::info!(
                controller,
                report = format_args!("{id:#04x}"),
                outcome = if accepted { "accepted" } else { "refused" },
                bytes,
                "DualSense HID feature set"
            );
        }
    }

    fn emit(&mut self, controller: u16, now: Instant) {
        tracing::info!(
            controller,
            reports = self.reports,
            flag0 = format_args!("{:#04x}", self.flag0),
            flag1 = format_args!("{:#04x}", self.flag1),
            flag2 = format_args!("{:#04x}", self.flag2),
            audio_ctl = format_args!("{:#04x}", self.audio_ctl),
            audio_ctl2 = format_args!("{:#04x}", self.audio_ctl2),
            power_save = format_args!("{:#04x}", self.power_save),
            rumble_left_peak = self.rumble_left_peak,
            rumble_right_peak = self.rumble_right_peak,
            iso_frames = self.iso_frames,
            actuator_peak = self.actuator_peak,
            speaker_peak = self.speaker_peak,
            "DualSense HID output and audio summary"
        );
        self.reports = 0;
        self.rumble_left_peak = 0;
        self.rumble_right_peak = 0;
        self.iso_frames = 0;
        self.speaker_peak = 0;
        self.actuator_peak = 0;
        self.last_logged = Some(now);
    }
}

pub struct DualSense {
    slot: u8,
    client: u16,
    input: [u8; 64],
    contacts: [Option<(u8, u32)>; 2],
    tracking: u8,
    dual_touch: bool,
    epoch: Instant,
    configuration: u8,
    alternate: [u8; 4],
    explicit: [bool; 4],
    idle: u8,
    protocol: u8,
    mute: [u8; 2],
    volume: [[i16; 5]; 2],
    volume_gains: [[f32; 2]; 2],
    rumble: Option<[u8; 4]>,
    rgb: Option<[u8; 3]>,
    triggers: [Option<[u8; 11]>; 2],
    pending: u8,
    waveform: bool,
    fallback: rumble::Rumble,
    noted_haptics: Option<&'static str>,
    diag: OutputDiag,
    packetizer: haptics::Packetizer,
    pcm: haptics::Queue,
    speaker_packetizer: haptics::Packetizer,
    speaker: haptics::Queue,
    capture: controller_audio::Capture,
    audio_flags: u8,
    audio_output: [u8; 8],
    audio_pending: bool,
    hid_seen: bool,
    audio_seen: bool,
    hid_only: bool,
    audio_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    audio_out_ready: Arc<AtomicBool>,
}
impl DualSense {
    pub fn new(slot: u8, client: u16) -> Self {
        assert!(slot < 16 && client < 16);
        let mut input = [0; 64];
        input[0] = 1;
        input[1..5].fill(128);
        input[8] = 8;
        input[25] = 0x20; // stationary +1 g on Y
        input[33] = 0x80;
        input[37] = 0x80;
        input[53] = 0x2a; // wired, charged
        input[54] = USB_STATUS_PLUGGED;
        Self {
            slot,
            client,
            input,
            contacts: [None; 2],
            tracking: 0,
            dual_touch: false,
            epoch: Instant::now(),
            configuration: 1,
            alternate: [0; 4],
            explicit: [false; 4],
            idle: 0,
            protocol: 1,
            mute: [0; 2],
            volume: [[0; 5]; 2],
            volume_gains: [[1.0; 2]; 2],
            rumble: None,
            rgb: None,
            triggers: [None; 2],
            pending: 0,
            waveform: false,
            fallback: Default::default(),
            noted_haptics: None,
            diag: Default::default(),
            packetizer: Default::default(),
            pcm: Default::default(),
            speaker_packetizer: Default::default(),
            speaker: Default::default(),
            capture: Default::default(),
            audio_flags: 0,
            audio_output: [0; 8],
            audio_pending: false,
            hid_seen: false,
            audio_seen: false,
            hid_only: false,
            audio_wake: None,
            audio_out_ready: Arc::new(AtomicBool::new(false)),
        }
    }
    /// Leaves out the audio interfaces and asks the bus for 100 mA. macOS never configures a
    /// device that asks for the full 500 mA of a virtual port, and makes a controller's
    /// microphone the Mac's default input.
    pub fn hid_only(&mut self) {
        self.hid_only = true;
    }
    /// Registers a non-blocking wake callback invoked whenever speaker or
    /// haptics PCM frames become ready to forward.
    pub fn set_audio_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.audio_wake = Some(wake);
    }
    /// Lock-free readiness flag mirroring whether speaker or haptics PCM frames
    /// are queued in this virtual DualSense.
    pub fn audio_ready_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.audio_out_ready)
    }
    fn notify_audio_out(&self) {
        self.audio_out_ready.store(true, Ordering::Release);
        if let Some(wake) = &self.audio_wake {
            wake();
        }
    }
    fn refresh_audio_out_ready(&self) {
        self.audio_out_ready.store(
            !self.speaker.is_empty() || !self.pcm.is_empty(),
            Ordering::Release,
        );
    }
    fn push_speaker_samples(&mut self, samples: Vec<u8>, now: Instant) {
        self.speaker.push(
            haptics::Frame {
                id: self.client,
                sequence: SPEAKER_SEQUENCES[self.slot as usize].fetch_add(1, Ordering::Relaxed),
                created: now,
                samples,
            },
            now,
        );
        self.notify_audio_out();
    }
    fn push_pcm_samples(&mut self, samples: Vec<u8>, now: Instant) {
        self.pcm.push(
            haptics::Frame {
                id: self.client,
                sequence: SEQUENCES[self.slot as usize].fetch_add(1, Ordering::Relaxed),
                created: now,
                samples,
            },
            now,
        );
        self.notify_audio_out();
    }
    fn flush_audio_tails(&mut self, now: Instant) {
        if self.audio_flags & controller_audio::PLAYBACK != 0 {
            if let Some(samples) = self.speaker_packetizer.flush_tail() {
                self.push_speaker_samples(samples, now);
            }
        } else {
            self.speaker_packetizer.clear();
        }
        if self.waveform {
            if let Some(samples) = self.packetizer.flush_tail() {
                self.push_pcm_samples(samples, now);
            }
        } else {
            self.packetizer.clear();
        }
    }
    pub fn capabilities(&mut self, caps: u16) {
        let waveform = caps & haptics::CAPABILITY != 0;
        if waveform != self.waveform {
            self.noted_haptics = None;
        }
        self.waveform = waveform;
        self.dual_touch = caps & 0x100 != 0;
        self.clear_pcm();
        self.pending = u8::from(self.rumble.is_some())
            | (u8::from(self.rgb.is_some()) << 1)
            | (u8::from(self.triggers[0].is_some()) << 3)
            | (u8::from(self.triggers[1].is_some()) << 2);
        self.audio_pending = true;
    }
    pub fn enumerated(&self) -> bool {
        self.hid_seen && (self.audio_seen || self.hid_only)
    }
    pub fn audio(&mut self, kind: u16, payload: &[u8]) {
        if kind == controller_audio::CONTROL {
            if let Some((id, flags)) = controller_audio::status(payload)
                && id == self.client
            {
                if flags & controller_audio::CAPTURE == 0 || flags & controller_audio::MUTED != 0 {
                    self.capture.clear();
                }
                if self.audio_flags & controller_audio::PLAYBACK == 0
                    && flags & controller_audio::PLAYBACK != 0
                {
                    self.audio_pending = true;
                }
                self.audio_flags = flags;
                self.input[54] =
                    USB_STATUS_PLUGGED | u8::from(flags & controller_audio::HEADPHONES != 0);
            }
        } else if kind == controller_audio::MICROPHONE
            && self.audio_flags & (controller_audio::CAPTURE | controller_audio::MUTED)
                == controller_audio::CAPTURE
            && let Some((id, seq, samples)) = controller_audio::pcm(payload)
            && id == self.client
        {
            self.capture.push(seq, samples, Instant::now());
        }
    }
    pub fn take_speaker(&mut self) -> Vec<haptics::Frame> {
        self.take_speaker_at(Instant::now())
    }
    /// Queued speaker PCM fresh at `now`, flushing a partial tail once idle for [`TAIL_IDLE`].
    pub fn take_speaker_at(&mut self, now: Instant) -> Vec<haptics::Frame> {
        if self.audio_flags & controller_audio::PLAYBACK != 0
            && let Some(samples) =
                self.speaker_packetizer
                    .flush_if_idle(now, TAIL_IDLE, TAIL_MAX_AGE)
        {
            self.push_speaker_samples(samples, now);
        }
        let frames = self.speaker.drain(now).collect();
        self.refresh_audio_out_ready();
        frames
    }
    pub fn suspend_audio(&mut self) {
        self.noted_haptics = None;
        self.diag.reset();
        self.audio_flags = 0;
        self.input[54] = USB_STATUS_PLUGGED;
        self.clear_pcm();
    }
    pub fn reset_feedback_state(&mut self) {
        self.noted_haptics = None;
        self.diag.reset();
        self.fallback.reset_sent();
    }
    pub fn clear_pcm(&mut self) {
        self.fallback.clear();
        self.speaker_packetizer.clear();
        self.speaker.retain_controllers(0);
        self.capture.clear();
        self.packetizer.clear();
        self.pcm.retain_controllers(0);
        self.refresh_audio_out_ready();
    }
    pub fn take_pcm(&mut self) -> Vec<haptics::Frame> {
        self.take_pcm_at(Instant::now())
    }
    /// The PCM still fresh at `now` (frames older than `haptics::MAX_AGE` are dropped),
    /// flushing a partial tail once idle for [`TAIL_IDLE`].
    pub fn take_pcm_at(&mut self, now: Instant) -> Vec<haptics::Frame> {
        if self.waveform
            && let Some(samples) = self.packetizer.flush_if_idle(now, TAIL_IDLE, TAIL_MAX_AGE)
        {
            self.push_pcm_samples(samples, now);
        }
        let frames = self.pcm.drain(now).collect();
        self.refresh_audio_out_ready();
        frames
    }
    /// Apply Moonlight state without requiring a VHF device.
    pub fn apply(&mut self, event: &Input) {
        match *event {
            Input::Controller {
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
                self.input[8] = match buttons & 15 {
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
                    (0x4000, 0x10),
                    (0x1000, 0x20),
                    (0x2000, 0x40),
                    (0x8000, 0x80),
                ] {
                    if buttons & mask != 0 {
                        self.input[8] |= bit;
                    }
                }
                self.input[9] =
                    (u8::from(left_trigger > 0) * 4) | (u8::from(right_trigger > 0) * 8);
                for (mask, bit) in [
                    (0x100, 1),
                    (0x200, 2),
                    (0x20, 0x10),
                    (0x10, 0x20),
                    (0x40, 0x40),
                    (0x80, 0x80),
                ] {
                    if buttons & mask != 0 {
                        self.input[9] |= bit;
                    }
                }
                self.input[10] = u8::from(buttons & 0x400 != 0)
                    | (u8::from(buttons & 0x100000 != 0) * 2)
                    | (u8::from(buttons & 0x200000 != 0) * 4);
            }
            Input::Motion { kind, xyz, .. } if matches!(kind, 1 | 2) => {
                let offset = if kind == 1 { 22 } else { 16 };
                let scale = if kind == 1 { 8192. / 9.80665 } else { 16. };
                for (i, v) in xyz.into_iter().enumerate() {
                    let value = (v * scale).clamp(-32768., 32767.) as i16;
                    self.input[offset + i * 2..offset + i * 2 + 2]
                        .copy_from_slice(&value.to_le_bytes());
                }
            }
            Input::ControllerTouch {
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
                    return;
                }
                let key = (touchpad, pointer);
                let existing = self.contacts.iter().position(|p| *p == Some(key));
                if matches!(event, 2 | 4 | 6) {
                    if let Some(i) = existing {
                        self.contacts[i] = None;
                        self.input[33 + i * 4] |= 0x80;
                    }
                } else if matches!(event, 1 | 3)
                    && let Some(i) =
                        existing.or_else(|| self.contacts.iter().position(Option::is_none))
                {
                    let at = 33 + i * 4;
                    if existing.is_none() {
                        self.tracking = self.tracking.wrapping_add(1) & 0x7f;
                        // A finger can stay down while the other wraps the 7-bit ID.
                        // Released contacts have bit 7 set, so they cannot match.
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
                }
            }
            Input::Battery { state, percent, .. } => {
                if percent <= 100 {
                    self.input[53] = ((u16::from(percent) * 10 + 50) / 100) as u8;
                }
                self.input[53] &= 15;
                self.input[53] |= match state {
                    3 | 4 => 0x10,
                    5 => 0x20,
                    _ => 0,
                };
            }
            _ => {}
        }
    }
    fn input_report(&mut self) -> Vec<u8> {
        self.input[7] = self.input[7].wrapping_add(1);
        // DualSense SensorTimestamp (28..32) ticks at 3 MHz (3 ticks/us) and
        // DeviceTimeStamp (49..53) ticks in microseconds.
        let elapsed_us = self.epoch.elapsed().as_micros();
        let sensor_ticks = elapsed_us.wrapping_mul(3) as u32;
        let device_us = elapsed_us as u32;
        self.input[28..32].copy_from_slice(&sensor_ticks.to_le_bytes());
        self.input[49..53].copy_from_slice(&device_us.to_le_bytes());
        self.input.to_vec()
    }
    fn hid_output(&mut self, bytes: &[u8]) -> bool {
        self.hid_output_at(bytes, Instant::now())
    }
    fn hid_output_at(&mut self, bytes: &[u8], now: Instant) -> bool {
        if !(48..=64).contains(&bytes.len()) || bytes[0] != 2 {
            return false;
        }
        // Real DualSense echoes output report 0x02's 32-bit HostTimestamp
        // (bytes 33..37) into input report 0x01 bytes 44..48.
        self.input[44..48].copy_from_slice(&bytes[33..37]);
        self.diag.record_output(self.client, bytes, now);
        // SDL and Steam Input stop emulated rumble with an unflagged zero report,
        // or on DualSense FW >= 0x0224 with `FLAG0_HAPTICS_SELECT` (`0x02`) while
        // clearing `FLAG0_COMPATIBLE_VIBRATION` (`0x01`) and `FLAG2_COMPATIBLE_VIBRATION` (`0x04`).
        let unflagged_stop = bytes[1] == 0
            && bytes[2] == 0
            && bytes[39] == 0
            && bytes[3] == 0
            && bytes[4] == 0
            && self.rumble.is_some_and(|motors| motors != [0; 4]);
        let haptics_deselect = (bytes[1] & 2 != 0)
            && (bytes[1] & 1 == 0)
            && (bytes[39] & 4 == 0)
            && self.rumble.is_some_and(|motors| motors != [0; 4]);
        if bytes[1] & 1 != 0 || bytes[39] & 4 != 0 || unflagged_stop {
            let motors = [0, bytes[4], 0, bytes[3]];
            if self.rumble.replace(motors) != Some(motors) {
                self.pending |= 1;
            }
        } else if haptics_deselect {
            let motors = [0; 4];
            if self.rumble.replace(motors) != Some(motors) {
                self.pending |= 1;
            }
        }
        if bytes[2] & 4 != 0 {
            let rgb = [bytes[45], bytes[46], bytes[47]];
            if self.rgb.replace(rgb) != Some(rgb) {
                self.pending |= 2;
            }
        }
        for (i, flag, offset) in [(0, 8, 22), (1, 4, 11)] {
            if bytes[1] & flag != 0 {
                let effect: [u8; 11] = bytes[offset..offset + 11].try_into().unwrap();
                if self.triggers[i].replace(effect) != Some(effect) {
                    self.pending |= flag;
                }
            }
        }
        // Preserve partial audio controls independently of triggers and lights,
        // only marking pending when a validity flag or byte actually changed.
        for &(byte_idx, out_idx, flag, src, target) in &[
            (1usize, 0usize, 0x10u8, 5usize, 2usize),
            (1, 0, 0x20, 6, 3),
            (1, 0, 0x40, 7, 4),
            (1, 0, 0x80, 8, 5),
            (2, 1, 0x01, 9, 6),
            (2, 1, 0x02, 10, 7),
        ] {
            if bytes[byte_idx] & flag != 0
                && ((self.audio_output[out_idx] & flag) == 0
                    || self.audio_output[target] != bytes[src])
            {
                self.audio_output[out_idx] |= flag;
                self.audio_output[target] = bytes[src];
                self.audio_pending = true;
            }
        }
        true
    }
    /// Wire feedback, without the controller index. Partial output reports
    /// never reset an omitted trigger, light or motor.
    pub fn take_feedback(&mut self) -> Vec<(u16, Vec<u8>)> {
        self.feedback_at(Instant::now(), true, true)
    }
    pub(super) fn converting(&self) -> bool {
        self.fallback.active()
    }
    pub(super) fn feedback_at(
        &mut self,
        now: Instant,
        vibration: bool,
        convert: bool,
    ) -> Vec<(u16, Vec<u8>)> {
        let pending = std::mem::take(&mut self.pending);
        let mut messages = vec![];
        if self.audio_pending && self.audio_flags & controller_audio::PLAYBACK != 0 {
            self.audio_pending = false;
            let mut control = vec![1, 2];
            control.extend_from_slice(&self.client.to_le_bytes());
            control.extend_from_slice(&self.audio_output);
            messages.push((controller_audio::CONTROL, control));
        }
        let hid = self.rumble.is_some_and(|motors| motors != [0; 4]);
        let (heard, fallback) =
            self.fallback
                .poll(now, vibration && convert && !self.waveform, hid);
        if heard {
            let action = if !vibration {
                "dropped (controller vibration off)"
            } else if !convert {
                "dropped (DualSense conversion off)"
            } else if hid {
                "dropped (game rumble active)"
            } else {
                "turned into rumble"
            };
            if self.noted_haptics != Some(action) {
                self.noted_haptics = Some(action);
                tracing::info!(controller = self.client, action, "DualSense actuator audio");
            }
        }
        if let Some(motors) = fallback {
            messages.push((0x010b, motors.to_vec()));
        } else if pending & 1 != 0 && !self.fallback.active() {
            messages.push((0x010b, self.rumble.unwrap().to_vec()));
        }
        if pending & 2 != 0 {
            messages.push((0x5502, self.rgb.unwrap().to_vec()));
        }
        if pending & 12 != 0 {
            let [left, right] = self.triggers.map(|t| t.unwrap_or([0; 11]));
            let mut data = vec![pending & 12, left[0], right[0]];
            data.extend_from_slice(&left[1..]);
            data.extend_from_slice(&right[1..]);
            messages.push((0x5503, data));
        }
        messages
    }
    fn declared_feature_len(id: u8) -> Option<usize> {
        match id {
            0x05 => Some(CALIBRATION.len()),
            0x08 => Some(48),
            0x09 => Some(20),
            0x0a => Some(27),
            0x20 => Some(FIRMWARE.len()),
            0x21 => Some(5),
            0x22 | 0x80 | 0x81 | 0x83 | 0x84 | 0xe0 | 0xf0 | 0xf1 | 0xf4 => Some(64),
            0x82 => Some(10),
            0x85 => Some(3),
            0xa0 => Some(2),
            0xf2 => Some(16),
            0xf5 => Some(4),
            _ => None,
        }
    }
    fn is_firmware_update_feature(id: u8) -> bool {
        matches!(id, 0xa0 | 0xe0 | 0xf0..=0xf2 | 0xf4 | 0xf5)
    }
    /// 12-hex USB serial matching feature report 0x09's MSB-first MAC
    /// (`02:59:42:55:52:0x`), keeping a stable Windows ContainerId per slot.
    fn usb_serial(&self) -> String {
        format!("0259425552{:02X}", self.slot)
    }
    fn feature(&self, id: u8) -> Option<Vec<u8>> {
        let len = Self::declared_feature_len(id)?;
        match id {
            0x05 => Some(CALIBRATION.to_vec()),
            0x20 => Some(FIRMWARE.to_vec()),
            0x09 => {
                let mut bytes = vec![0; len];
                bytes[..10].copy_from_slice(&[9, self.slot, 0x52, 0x55, 0x42, 0x59, 2, 8, 0x25, 0]);
                Some(bytes)
            }
            _ => {
                let mut bytes = vec![0; len];
                bytes[0] = id;
                Some(bytes)
            }
        }
    }
}

impl DualSense {
    /// The HID interface alone, as interface 0 of a configuration without audio.
    fn control_hid_only(&mut self, s: &Setup, data: &[u8]) -> Option<Vec<u8>> {
        const HID: std::ops::Range<usize> = 195..227;
        let mut setup = *s;
        match s.request_type & 0x1f {
            1 if s.index == 0 => setup.index = 3,
            // The audio interfaces and their endpoints are not there.
            1 => return None,
            2 if s.request_type & 0x60 != 0 => return None,
            _ => {}
        }
        let mut answer = self.control_composite(&setup, data)?;
        if s.request_type == 0x80 && s.request == 6 && matches!(s.value >> 8, 2 | 7) {
            let mut only = answer[..9].to_vec();
            only.extend_from_slice(&answer[HID]);
            let length = only.len() as u16;
            only[2..4].copy_from_slice(&length.to_le_bytes());
            only[4] = 1; // one interface
            only[8] = 50; // 100 mA
            only[11] = 0; // its number
            answer = only;
        }
        Some(answer)
    }
    fn control_composite(&mut self, s: &Setup, data: &[u8]) -> Option<Vec<u8>> {
        let Setup {
            request_type: ty,
            request: code,
            value,
            index,
            length,
        } = *s;
        if ty & 0x80 == 0 && data.len() < usize::from(length) {
            return None;
        }
        if (ty, code, value) == (0x23, 3, 4) {
            // usbip-win2's synthetic port reset
            self.configuration = 1;
            self.alternate = [0; 4];
            self.explicit = [false; 4];
            self.clear_pcm();
            return Some(vec![]);
        }
        if ty & 0x60 == 0 {
            return match (ty, code) {
                (0x80 | 0x81, 6) => match value >> 8 {
                    1 => Some(DEVICE.to_vec()),
                    2 => Some(CONFIGURATION.to_vec()),
                    3 => match value as u8 {
                        0 => Some(vec![4, 3, 9, 4]),
                        1 => Some(usb_string("Sony Interactive Entertainment")),
                        2 => Some(usb_string("DualSense Wireless Controller")),
                        3 => Some(usb_string(&self.usb_serial())),
                        _ => None,
                    },
                    6 => Some(vec![10, 6, 0, 2, 0, 0, 0, 64, 1, 0]),
                    7 => {
                        let mut other = CONFIGURATION.to_vec();
                        other[1] = 7;
                        let mut at = 0;
                        while at < other.len() {
                            if other[at + 1] == 5 {
                                other[at + 6] = if other[at + 3] & 3 == 1 { 1 } else { 4 };
                            }
                            at += usize::from(other[at]);
                        }
                        Some(other)
                    }
                    0x21 if index == 3 => Some(CONFIGURATION[204..213].to_vec()),
                    0x22 if index == 3 => {
                        self.hid_seen = true;
                        Some(REPORT.to_vec())
                    }
                    _ => None,
                },
                (0x80..=0x82, 0) => Some(vec![u8::from(ty == 0x80), 0]),
                (0..=2, 1 | 3 | 5) => Some(vec![]),
                (0, 9) if value <= 1 => {
                    self.configuration = value as u8;
                    self.alternate = [0; 4];
                    self.explicit = [false; 4];
                    self.clear_pcm();
                    Some(vec![])
                }
                (0x80, 8) => Some(vec![self.configuration]),
                (1, 11) if index < 4 && value <= u16::from(matches!(index, 1 | 2)) => {
                    self.alternate[index as usize] = value as u8;
                    self.explicit[index as usize] = true;
                    if index == 1 && value == 0 {
                        // Flush any partial < 240-frame tail and keep already-queued frames so
                        // `gamepad_thread` still delivers the end of a short SFX cleanly.
                        self.flush_audio_tails(Instant::now());
                    } else if index == 2 && value == 0 {
                        self.capture.clear();
                    }
                    Some(vec![])
                }
                (0x81, 10) if index < 4 => Some(vec![self.alternate[index as usize]]),
                _ => None,
            };
        }
        if ty & 0x60 != 0x20 {
            return None;
        }
        if ty & 0x1f == 1 && index == 3 {
            return match (ty, code, value >> 8) {
                (0xa1, 1, 1) if value as u8 == 1 => Some(self.input_report()),
                (0xa1, 1, 3) => {
                    let id = value as u8;
                    let answer = self.feature(id);
                    self.diag
                        .note_feature_get(self.client, id, answer.as_ref().map(Vec::len));
                    answer
                }
                (0x21, 9, 2) if value as u8 == 2 => {
                    let accepted = if length == 47 {
                        let mut report = vec![2];
                        report.extend_from_slice(&data[..47]);
                        self.hid_output(&report)
                    } else {
                        self.hid_output(data)
                    };
                    accepted.then(Vec::new)
                }
                (0x21, 9, 3) if !data.is_empty() && data[0] == value as u8 && length <= 64 => {
                    let id = value as u8;
                    let accepted = !Self::is_firmware_update_feature(id);
                    self.diag
                        .note_feature_set(self.client, id, usize::from(length), accepted);
                    accepted.then(Vec::new)
                }
                (0x21, 10, _) => {
                    self.idle = (value >> 8) as u8;
                    Some(vec![])
                }
                (0xa1, 2, _) => Some(vec![self.idle]),
                (0x21, 11, _) if value <= 1 => {
                    self.protocol = value as u8;
                    Some(vec![])
                }
                (0xa1, 3, _) => Some(vec![self.protocol]),
                _ => None,
            };
        }
        if ty & 0x1f == 2 && matches!(index, 1 | 0x82) && value == 0x0100 {
            return match (ty & 0x80, code) {
                (0x80, 0x81..=0x84) => Some(vec![0x80, 0xbb, 0]),
                (0, 1) if length == 3 && data[..3] == [0x80, 0xbb, 0] => Some(vec![]),
                _ => None,
            };
        }
        let unit = index >> 8;
        let channel = (value & 255) as usize;
        let selector = value >> 8;
        if ty & 0x1f != 1
            || index & 255 != 0
            || !matches!(unit, 2 | 5)
            || channel > if unit == 2 { 4 } else { 2 }
        {
            return None;
        }
        self.audio_seen = true;
        let control = usize::from(unit == 5);
        match (selector, ty & 0x80, code) {
            (1, 0x80, 0x81) if channel == 0 => Some(vec![self.mute[control]]),
            (1, 0, 1) if channel == 0 && length == 1 => {
                self.mute[control] = u8::from(data[0] != 0);
                Some(vec![])
            }
            (2, 0x80, 0x81..=0x84) => {
                let value: i16 = match code {
                    0x81 => self.volume[control][channel],
                    0x82 => {
                        if unit == 2 {
                            -25600
                        } else {
                            0
                        }
                    }
                    0x83 => {
                        if unit == 2 {
                            0
                        } else {
                            12288
                        }
                    }
                    _ => {
                        if unit == 2 {
                            256
                        } else {
                            122
                        }
                    }
                };
                Some(value.to_le_bytes().to_vec())
            }
            (2, 0, 1) if length == 2 => {
                self.volume[control][channel] = i16::from_le_bytes([data[0], data[1]]);
                self.volume_gains[control] = volume_gains(&self.volume[control]);
                Some(vec![])
            }
            _ => None,
        }
    }
}

impl Device for DualSense {
    fn describe(&self) -> UsbDevice {
        UsbDevice {
            speed: 3,
            vendor: 0x054c,
            product: 0x0ce6,
            release: 0x0100,
            interfaces: if self.hid_only {
                vec![(3, 0, 0)]
            } else {
                vec![(1, 1, 0), (1, 2, 0), (1, 2, 0), (3, 0, 0)]
            },
        }
    }
    fn control(&mut self, s: &Setup, data: &[u8]) -> Option<Vec<u8>> {
        if self.hid_only {
            return self.control_hid_only(s, data);
        }
        self.control_composite(s, data)
    }
    fn interrupt(&mut self, endpoint: u8) -> Option<Vec<u8>> {
        (endpoint == 4 && self.configuration == 1).then(|| {
            self.hid_seen = true;
            self.input_report()
        })
    }
    fn output(&mut self, endpoint: u8, data: &[u8]) -> bool {
        endpoint == 3 && self.configuration == 1 && self.hid_output(data)
    }
    fn iso_layout(&self, endpoint: u8, input: bool) -> Option<(usize, usize)> {
        if self.configuration != 1
            || !(endpoint == 1 && !input || endpoint == 2 && input)
            || (self.explicit[endpoint as usize] && self.alternate[endpoint as usize] == 0)
        {
            return None;
        }
        Some(if input { (196, 4) } else { (392, 8) })
    }
    fn iso_discontinuity(&mut self) {
        self.clear_pcm();
    }
    fn iso(&mut self, endpoint: u8, input: bool, data: &[u8], length: usize) -> Option<Vec<u8>> {
        let (max, align) = self.iso_layout(endpoint, input)?;
        if length > max || !length.is_multiple_of(align) || (!input && data.len() != length) {
            return None;
        }
        self.alternate[endpoint as usize] = 1;
        if input {
            let n = length.min(192);
            if self.mute[1] != 0
                || self.audio_flags & (controller_audio::CAPTURE | controller_audio::MUTED)
                    != controller_audio::CAPTURE
            {
                self.capture.clear();
                return Some(vec![0; n]);
            }
            let mut samples = self.capture.read(n, Instant::now());
            audio_volume(&mut samples, self.volume_gains[1], false);
            return Some(samples);
        }
        let need_playback = self.audio_flags & controller_audio::PLAYBACK != 0;
        let now = Instant::now();
        let frames = data.as_chunks::<8>().0;
        self.diag.record_iso(self.client, frames, now);
        if need_playback {
            let mut packetizer = std::mem::take(&mut self.speaker_packetizer);
            if frames.is_empty() {
                packetizer.push_with(&[], now, |_| {});
            } else {
                let mut stereo = [0u8; 196];
                for chunk in frames.chunks(49) {
                    let len = copy_stereo_slice::<0>(chunk, &mut stereo);
                    audio_volume(&mut stereo[..len], self.volume_gains[0], self.mute[0] != 0);
                    packetizer.push_with(&stereo[..len], now, |samples| {
                        self.push_speaker_samples(samples, now);
                    });
                }
            }
            self.speaker_packetizer = packetizer;
        }
        if self.waveform {
            // Windows/game audio already applies volume. Preserve only the two
            // actuator channels byte-for-byte; speaker sound travels separately.
            let mut packetizer = std::mem::take(&mut self.packetizer);
            if frames.is_empty() {
                packetizer.push_with(&[], now, |_| {});
            } else {
                let mut stereo = [0u8; 196];
                for chunk in frames.chunks(49) {
                    let len = copy_stereo_slice::<4>(chunk, &mut stereo);
                    packetizer.push_with(&stereo[..len], now, |samples| {
                        self.push_pcm_samples(samples, now);
                    });
                }
            }
            self.packetizer = packetizer;
        } else if !data.is_empty() {
            self.fallback.push(data, now);
        }
        Some(vec![])
    }
}
fn copy_stereo_slice<const OFFSET: usize>(frames: &[[u8; 8]], out: &mut [u8; 196]) -> usize {
    for (frame, dst) in frames.iter().zip(out.as_chunks_mut::<4>().0) {
        dst.copy_from_slice(&frame[OFFSET..OFFSET + 4]);
    }
    frames.len() * 4
}

fn volume_gains(volume: &[i16; 5]) -> [f32; 2] {
    std::array::from_fn(|channel| {
        let db = (i32::from(volume[0]) + i32::from(volume[channel + 1])) as f32 / 256.;
        if db == 0. {
            1.0
        } else {
            10_f32.powf(db.clamp(-100., 40.) / 20.)
        }
    })
}

#[inline(always)]
fn scale_s16(sample: i16, gain: f32) -> i16 {
    let scaled = f32::from(sample) * gain;
    if scaled >= 32767. {
        32767
    } else if scaled <= -32768. {
        -32768
    } else {
        let v = f64::from(scaled);
        (v + 0.5_f64.copysign(v)) as i16
    }
}

fn audio_volume(samples: &mut [u8], gains: [f32; 2], muted: bool) {
    if muted {
        samples.fill(0);
        return;
    }
    let [gl, gr] = gains;
    if gl == 1.0 && gr == 1.0 {
        return;
    }
    if gl != 1.0 && gr != 1.0 {
        for frame in samples.as_chunks_mut::<4>().0 {
            let l = scale_s16(i16::from_le_bytes([frame[0], frame[1]]), gl).to_le_bytes();
            let r = scale_s16(i16::from_le_bytes([frame[2], frame[3]]), gr).to_le_bytes();
            *frame = [l[0], l[1], r[0], r[1]];
        }
    } else {
        let (at, gain) = if gl != 1.0 { (0, gl) } else { (2, gr) };
        for frame in samples.as_chunks_mut::<4>().0 {
            let scaled = scale_s16(i16::from_le_bytes([frame[at], frame[at + 1]]), gain);
            frame[at..at + 2].copy_from_slice(&scaled.to_le_bytes());
        }
    }
}
fn usb_string(s: &str) -> Vec<u8> {
    let mut bytes = vec![(s.encode_utf16().count() * 2 + 2) as u8, 3];
    for code in s.encode_utf16() {
        bytes.extend_from_slice(&code.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests;
