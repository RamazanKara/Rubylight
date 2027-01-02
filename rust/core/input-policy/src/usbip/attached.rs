//! A controller keeps its host-wide slot until the USB/IP export and its
//! native importer are both gone, even after a failed or cancelled attach.
use super::{Device, Export};
use crate::{
    dualsense::{self, DualSense},
    haptics,
    input::Input,
    steam_deck::{self, SteamDeck},
    switch2::{self, Switch2Pro},
};
use anyhow::{Context, Result};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// The host verifies the connecting peer and owns the kernel import.
/// `close` ends the export at the point required by the native driver.
pub trait Importer: Send + 'static {
    /// Current 1 ms frame on the importing host controller, if it has a bus clock.
    fn bus_frame() -> u32 {
        0
    }
    fn start_thread() -> Box<dyn std::any::Any>;
    fn connected(peer: SocketAddr, server: SocketAddr) -> Result<bool>;
    fn attach(&self, tcp: u16) -> Result<u32>;
    fn detach(&self, hub: Option<u32>, tcp: u16, linked: bool, close: impl FnOnce());
}

pub trait Slot {
    fn id(&self) -> u16;
    /// Steam and the host distinguish controllers by serial even when both
    /// clients call their own controller zero.
    fn serial(&self) -> String {
        format!("BUTTERPOLLO{}", self.id())
    }
}

/// Only the device-specific feedback state differs. Keep the audio-ready
/// flag outside the export lock so an idle audio poll stays one atomic load.
pub struct AttachedPad<D: Device, H: Importer, S, F> {
    export: Option<Export<D>>,
    driver: Option<H>,
    hub: Option<u32>,
    feedback: F,
    _slot: S,
    #[cfg(any(test, feature = "test-internals"))]
    on_detach: Option<Box<dyn FnOnce() + Send>>,
}

impl<D: Device, H: Importer, S, F> AttachedPad<D, H, S, F> {
    fn attach(driver: H, slot: S, device: D, period: Duration, feedback: F) -> Result<Self> {
        let export = Export::serve(
            device,
            period,
            haptics::MAX_AGE,
            H::start_thread,
            |peer, server| {
                H::connected(peer, server).unwrap_or_else(|error| {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "USB/IP peer verification failed"
                    );
                    false
                })
            },
            H::bus_frame,
        )
        .context("starting the USB/IP server")?;
        let tcp = export.port();
        let mut pad = Self {
            export: Some(export),
            driver: Some(driver),
            hub: None,
            feedback,
            _slot: slot,
            #[cfg(any(test, feature = "test-internals"))]
            on_detach: None,
        };
        // Failure may still leave a persistent reconnect request in the importer.
        pad.hub = Some(pad.driver.as_ref().unwrap().attach(tcp)?);
        Ok(pad)
    }

    pub fn port(&self) -> u32 {
        self.hub.unwrap_or_default()
    }

    pub fn linked(&self) -> bool {
        self.export.as_ref().is_none_or(Export::imported)
    }

    #[cfg(any(test, feature = "test-internals"))]
    fn fixture(slot: S, export: Option<Export<D>>, feedback: F) -> Self {
        Self {
            export,
            driver: None,
            hub: None,
            feedback,
            _slot: slot,
            on_detach: None,
        }
    }

    #[cfg(any(test, feature = "test-internals"))]
    pub fn on_detach(mut self, run: impl FnOnce() + Send + 'static) -> Self {
        self.on_detach = Some(Box::new(run));
        self
    }
}

impl<D: Device, H: Importer, S, F> Drop for AttachedPad<D, H, S, F> {
    fn drop(&mut self) {
        #[cfg(any(test, feature = "test-internals"))]
        if let Some(run) = self.on_detach.take() {
            run();
        }
        if let (Some(driver), Some(export)) = (&self.driver, self.export.take()) {
            driver.detach(self.hub, export.port(), export.imported(), || drop(export));
        }
    }
}

/// A virtual mouse or touchpad shares the same authenticated import and
/// teardown, without reserving a numbered controller slot.
impl<D: Device, H: Importer> AttachedPad<D, H, (), ()> {
    pub fn plug(driver: H, device: D, period: Duration) -> Result<Self> {
        Self::attach(driver, (), device, period, ())
    }

    pub fn export(&self) -> Option<&Export<D>> {
        self.export.as_ref()
    }

    #[cfg(any(test, feature = "test-internals"))]
    pub fn stub() -> Self {
        Self::fixture((), None, ())
    }
}

type Motors = (u16, u16);
pub type DeckPad<H, S> = AttachedPad<SteamDeck, H, S, Option<Motors>>;
pub type Switch2Pad<H, S> = AttachedPad<Switch2Pro, H, S, Option<Motors>>;
pub type DualSensePad<H, S> = AttachedPad<DualSense, H, S, Arc<AtomicBool>>;

impl<D: Device, H: Importer, S> AttachedPad<D, H, S, Option<Motors>> {
    pub fn reset_feedback_state(&mut self) {
        self.feedback = None;
    }
    fn rumble(&mut self, take: impl FnOnce(&mut D) -> Option<Motors>) -> Option<(u16, Vec<u8>)> {
        let motors = self.export.as_ref()?.with(take)?;
        if self.feedback.replace(motors) == Some(motors) {
            return None;
        }
        let [lo0, lo1] = motors.0.to_le_bytes();
        let [hi0, hi1] = motors.1.to_le_bytes();
        Some((4, vec![lo0, lo1, hi0, hi1, 0, 0, 0, 0]))
    }
}

impl<H: Importer, S: Slot> DeckPad<H, S> {
    pub fn plug(driver: H, slot: S) -> Result<Self> {
        let device = SteamDeck::new(&slot.serial());
        Self::attach(driver, slot, device, steam_deck::REPORT_PERIOD, None)
    }
    pub fn apply(&self, event: &Input) {
        if let Some(export) = &self.export
            && export.with(|deck| deck.state.apply(event))
        {
            export.changed();
        }
    }
    pub fn feedback(&mut self) -> Option<(u16, Vec<u8>)> {
        self.rumble(SteamDeck::take_rumble)
    }
    #[cfg(any(test, feature = "test-internals"))]
    pub fn stub(slot: S) -> Self {
        Self::fixture(slot, None, None)
    }
    #[cfg(any(test, feature = "test-internals"))]
    pub fn unlinked(slot: S) -> Self {
        let export = Export::listen(SteamDeck::new(&slot.serial()), steam_deck::REPORT_PERIOD);
        Self::fixture(slot, Some(export.unwrap()), None)
    }
}

impl<H: Importer, S: Slot> Switch2Pad<H, S> {
    pub fn plug(driver: H, slot: S) -> Result<Self> {
        let device = Switch2Pro::new(&slot.serial());
        Self::attach(driver, slot, device, switch2::REPORT_PERIOD, None)
    }
    /// The driver calibrates its motion clock against 4 ms reports.
    pub fn apply(&self, event: &Input) {
        if let Some(export) = &self.export
            && export.with(|pad| pad.state.apply(event) && pad.immediate())
        {
            export.changed();
        }
    }
    pub fn feedback(&mut self) -> Option<(u16, Vec<u8>)> {
        self.rumble(Switch2Pro::take_rumble)
    }
}

impl<H: Importer, S: Slot> DualSensePad<H, S> {
    #[cfg(any(test, feature = "test-internals"))]
    pub fn unlinked(slot: S) -> Self {
        let device = DualSense::new(slot.id() as u8, 0);
        let audio_ready = device.audio_ready_flag();
        let export = Export::listen(device, dualsense::REPORT_PERIOD).unwrap();
        Self::fixture(slot, Some(export), audio_ready)
    }
    /// Feed actuator audio through the same endpoint as the virtual USB driver.
    #[cfg(any(test, feature = "test-internals"))]
    pub fn actuator_hit(&self) {
        use crate::usbip::Device;
        let samples = [0, 0, 0, 0, 0, 70, 0, 70].repeat(48);
        self.export.as_ref().unwrap().with(|pad| {
            pad.iso(1, false, &samples, samples.len()).unwrap();
        });
    }
    /// Feed 1 ms of 60 Hz actuator audio through the virtual USB endpoint.
    #[cfg(any(test, feature = "test-internals"))]
    pub fn actuator_wave(&self, ms: usize) {
        use crate::usbip::Device;
        let samples: Vec<u8> = (ms * 48..(ms + 1) * 48)
            .flat_map(|i| {
                let phase = i as f32 * std::f32::consts::TAU * 60. / 48_000.;
                let s = (22_000. * phase.sin()) as i16;
                [0i16, 0, s, s].into_iter().flat_map(i16::to_le_bytes)
            })
            .collect();
        self.export.as_ref().unwrap().with(|pad| {
            pad.iso(1, false, &samples, samples.len()).unwrap();
        });
    }
    /// The battery byte of the report Windows reads, asked for as its HID driver does.
    #[cfg(any(test, feature = "test-internals"))]
    pub fn battery(&self) -> u8 {
        use crate::usbip::{Device, Setup};
        let get_input_report = Setup {
            request_type: 0xa1,
            request: 1,
            value: 0x0101,
            index: 3,
            length: 64,
        };
        let export = self.export.as_ref().unwrap();
        export
            .with(|device| device.control(&get_input_report, &[]))
            .unwrap()[53]
    }
    pub fn plug(
        driver: H,
        slot: S,
        client: u16,
        caps: u16,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let mut device = DualSense::new(slot.id() as u8, client);
        device.capabilities(caps);
        #[cfg(target_os = "macos")]
        device.hid_only();
        if let Some(wake) = wake {
            device.set_audio_wake(wake);
        }
        let audio_ready = device.audio_ready_flag();
        let pad = Self::attach(driver, slot, device, dualsense::REPORT_PERIOD, audio_ready)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while !pad
            .export
            .as_ref()
            .is_some_and(|e| e.with(|d| d.enumerated()))
        {
            if cancel.load(Ordering::Acquire) {
                anyhow::bail!("DualSense USB attachment cancelled before enumeration finished");
            }
            if std::time::Instant::now() >= deadline {
                let (system, interfaces) = if cfg!(windows) {
                    ("Windows", "HID/audio")
                } else if cfg!(target_os = "macos") {
                    ("macOS", "HID")
                } else {
                    ("Linux", "HID/audio")
                };
                anyhow::bail!(
                    "{system} has not finished enumerating the DualSense {interfaces} interfaces"
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(pad)
    }
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Some(export) = &self.export {
            export.with(|device| device.set_audio_wake(wake));
        }
    }
    pub fn audio_out_ready(&self) -> bool {
        self.feedback.load(Ordering::Acquire)
    }
    pub fn audio(&self, kind: u16, payload: &[u8]) {
        if let Some(export) = &self.export {
            export.with(|d| d.audio(kind, payload));
        }
    }
    pub fn speaker(&self) -> Vec<haptics::Frame> {
        self.export
            .as_ref()
            .map(|e| e.with(DualSense::take_speaker))
            .unwrap_or_default()
    }
    pub fn apply(&self, event: &Input) {
        if let Some(export) = &self.export {
            export.with(|device| device.apply(event));
            export.changed();
        }
    }
    pub fn capabilities(&self, caps: u16) {
        if let Some(export) = &self.export {
            export.with(|device| device.capabilities(caps));
        }
    }
    pub fn feedback(&self) -> Vec<(u16, Vec<u8>)> {
        self.export
            .as_ref()
            .map(|e| e.with(DualSense::take_feedback))
            .unwrap_or_default()
    }
    pub fn feedback_with_policy(
        &self,
        policy: &crate::input_policy::Policy,
        haptics_on: bool,
    ) -> Vec<(u16, Vec<u8>)> {
        self.export
            .as_ref()
            .map(|e| {
                e.with(|pad| {
                    pad.feedback_at(
                        std::time::Instant::now(),
                        policy.forward_rumble && haptics_on,
                        policy.dualsense_rumble,
                    )
                })
            })
            .unwrap_or_default()
    }
    pub fn reset_feedback_state(&self) {
        if let Some(export) = &self.export {
            export.with(DualSense::reset_feedback_state);
        }
    }
    pub fn converting(&self) -> bool {
        self.export
            .as_ref()
            .is_some_and(|e| e.with(|pad| pad.converting()))
    }
    pub fn haptics(&self) -> Vec<haptics::Frame> {
        self.export
            .as_ref()
            .map(|e| e.with(DualSense::take_pcm))
            .unwrap_or_default()
    }
    pub fn clear_pcm(&self) {
        if let Some(export) = &self.export {
            export.with(DualSense::suspend_audio);
        }
    }
}
