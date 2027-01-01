//! The video encoder of a stream: VideoToolbox, on the Mac's own media engine.
//!
//! Hardware profiles are tested by encoding a picture during discovery. There is no way
//! round to an encoder on the CPU: a hardware encoder that cannot start is the error the stream
//! reports.
//!
//! Each encoder has its own thread. Pictures go in, an event tells of output, and the backlog
//! says when the next picture is welcome. A session that macOS ends, as it does when the Mac
//! sleeps, is an error that the host answers with a new encoder.

mod annexb;
mod check;
mod convert;
pub(crate) use convert::readable_bgra;
mod failure;
mod limit;
mod panel;
mod plan;
mod references;
mod session;
mod throughput;
mod worker;

use crate::{
    capture::{Device, GpuImage, Image},
    compute::FocusSettings,
    overlay::Overlay,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
pub use butterpollo_media_policy::capture_policy::picture::scale_cursor_hotspot;
pub use butterpollo_media_policy::encoded::{Encoded, NotOnThisGpu, SizeTooLarge, Unit};
use butterpollo_media_policy::{
    WarningSink, encoder_focus, hdr, rate_change::Settled, recorded_warnings, rtsp::Negotiated,
};
pub use check::{Rehearsed, SharedDevice};
use plan::{Control, Plan};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use worker::{Job, Worker};

const FOCUS: &str = "VideoToolbox can't give parts of the picture more of the bitrate";

/// The visible pointer hotspot in encoded picture coordinates.
pub fn focus_cursor(image: &GpuImage, target: (u32, u32)) -> Option<(i32, i32)> {
    Some(image.pointer()?.focus((image.width, image.height), target))
}

pub struct Encoder {
    worker: Worker,
    ltr: bool,
    plan: Plan,
    adapter: String,
    /// The GPU its pictures come from.
    device: usize,
    /// A check reuses the device it selected for pictures in host memory.
    probe: Option<Device>,
    kbps: u32,
    /// The host's cap on one picture, in bytes.
    cap: Option<u64>,
    /// The host's bound for a scene cut's inter picture, 0 when it has none.
    cut: u64,
    /// The number of the next picture, which is the stream's frame number.
    next: u64,
    /// The number of the last keyframe.
    keyframe: Option<u64>,
    repeat: bool,
    last_submitted: Option<Instant>,
    overlay: Option<Overlay>,
    metadata: Option<hdr::Metadata>,
}

/// Ask for native 420v before capture starts. Never subsample a source that
/// needs scaling, HDR, higher precision or a different chroma layout.
pub fn native_capture(stream: &Negotiated, config: &Config) -> Option<crate::capture::Yuv420> {
    Plan::new(stream, config).ok()?.native_capture()
}

/// DESCRIBE comes before a client chooses a codec or bitrate. Only offer repair
/// when 8-bit HEVC fits low-latency control even at the lowest bitrate.
pub fn offers_invalidation(stream: &Negotiated, config: &Config) -> bool {
    Plan::new(stream, config).is_ok_and(|plan| plan.can_repair())
}

fn open(stream: &Negotiated, device: &Device, tuning: &Config, probe: bool) -> Result<Encoder> {
    let started = Instant::now();
    let fast = plan::TAKES_FAST.load(std::sync::atomic::Ordering::Relaxed);
    let (plan, session) = session_for(Plan::new(stream, tuning)?, |plan| {
        session::Session::open(plan, fast)
    })?;
    let encoder = start(plan, session, device, probe)?;
    tracing::info!(
        codec = plan.codec.name(),
        width = plan.width,
        height = plan.height,
        control = ?plan.control,
        open_ms = started.elapsed().as_secs_f64() * 1000.,
        "video encoder opened"
    );
    Ok(encoder)
}

/// Opens what `plan` asks for. Where macOS refuses the faster mode that low-latency control needs
/// for 4K, that control would miss every second picture: the ordinary one takes over, as before.
fn session_for<S>(mut plan: Plan, open: impl Fn(&Plan) -> Result<S>) -> Result<(Plan, S)> {
    let session = match open(&plan) {
        Err(error) if plan.throughput() => {
            tracing::warn!(%error, "no faster mode for low-latency control; the ordinary control takes this size");
            plan.control = Control::Streaming;
            open(&plan)?
        }
        opened => opened?,
    };
    Ok((plan, session))
}

fn start(plan: Plan, session: session::Session, device: &Device, probe: bool) -> Result<Encoder> {
    Ok(Encoder {
        ltr: session.view.is_some(),
        worker: Worker::start(plan, session, probe)?,
        plan,
        adapter: device.display.adapter.clone(),
        device: device.key(),
        probe: probe.then(|| device.clone()),
        kbps: plan.kbps,
        cap: None,
        cut: 0,
        next: 1,
        keyframe: None,
        repeat: false,
        last_submitted: None,
        overlay: None,
        metadata: (plan.matrix == plan::Matrix::Pq).then(hdr::Metadata::default),
    })
}

impl Encoder {
    pub fn new(config: &Negotiated, display: &str) -> Result<Self> {
        Self::new_options(config, display, &Config::default())
    }

    /// For pictures in host memory, such as the codec probe's, which [`Self::encode`] waits for.
    pub fn new_options(config: &Negotiated, display: &str, tuning: &Config) -> Result<Self> {
        Self::new_checking(config, display, tuning, &mut SharedDevice::default())
    }

    pub fn new_checking(
        config: &Negotiated,
        display: &str,
        tuning: &Config,
        shared: &mut SharedDevice,
    ) -> Result<Self> {
        open(config, shared.open(display, tuning)?, tuning, true)
    }

    pub fn new_gpu(config: &Negotiated, image: &GpuImage) -> Result<Self> {
        Self::new_gpu_options(config, image, &Config::default())
    }

    pub fn new_gpu_options(config: &Negotiated, image: &GpuImage, tuning: &Config) -> Result<Self> {
        Self::new_gpu_reported(config, image, tuning, &recorded_warnings())
    }

    pub fn new_gpu_reported(
        config: &Negotiated,
        image: &GpuImage,
        tuning: &Config,
        warnings: &Arc<dyn WarningSink>,
    ) -> Result<Self> {
        Self::new_gpu_reported_with_compute(config, image, tuning, warnings, true)
    }

    pub fn new_gpu_reported_with_compute(
        config: &Negotiated,
        image: &GpuImage,
        tuning: &Config,
        warnings: &Arc<dyn WarningSink>,
        _allow_compute: bool,
    ) -> Result<Self> {
        for code in [
            "encoder_conversion",
            "encoder_frame_size",
            "encoder_intra_refresh",
            "hdr_dynamic_metadata",
        ] {
            warnings.clear(code);
        }
        open(config, &image.gpu, tuning, false)
    }

    /// Whether the host works out a limit for each picture.
    pub fn uses_frame_cap(&self) -> bool {
        true
    }

    /// Holds keyframes and scene cuts to `bytes` under low-latency control. The streaming control
    /// has nothing that bounds one picture: there it only halves a keyframe, which may still be
    /// ten times over. `keyframes_over_cap` counts those.
    pub fn set_frame_cap(&mut self, bytes: u64, _floor: u64) -> Option<u64> {
        if bytes > 0 {
            self.cap = Some(bytes);
        }
        self.cap
    }

    pub fn frame_cap(&self) -> Option<u64> {
        self.cap
    }

    /// None: the rate control counts by the pictures' times, so a game below the stream's rate
    /// gets the bits of its missing pictures already, down to 20 pictures a second.
    pub fn raise_limit(&mut self) -> Option<u32> {
        None
    }

    /// A new bitrate holds from the next picture, as set.
    pub fn settles_bitrates(&self) -> bool {
        false
    }

    pub fn settled(&self, _kbps: u32) -> Option<Settled> {
        None
    }

    pub fn set_raised(&mut self, _raised: bool) {}

    pub fn conversion_setup(&self) -> Option<Duration> {
        None
    }

    pub fn set_cut_limit(&mut self, bytes: u64) {
        self.cut = bytes;
    }

    pub fn reencoded_cuts(&self) -> u64 {
        self.worker.reencoded()
    }

    pub fn keyframes_over_cap(&self) -> u64 {
        self.worker.keyframes_over_cap()
    }

    pub fn keyframe_cap_scale(&self) -> f64 {
        1.
    }

    pub fn set_hdr_metadata(&mut self, metadata: hdr::Metadata) {
        if self.metadata.is_some() {
            self.metadata = Some(metadata);
        }
    }

    pub fn set_hdr_target(&mut self, _nits: u16) {}

    pub fn set_luminance(&mut self, _white_nits: f32, _linear_scale: f32) {}

    pub fn set_packets_lost(&mut self, _lost: impl FnOnce() -> bool) {}

    pub fn set_repeat(&mut self, repeat: bool) {
        self.repeat = repeat;
    }

    /// Gives the picture to the encoder's thread and returns what is done already.
    pub fn encode_gpu(
        &mut self,
        image: &GpuImage,
        idr: bool,
        bitrate: u32,
    ) -> Result<Vec<Encoded>> {
        let mut output = Vec::new();
        self.encode_gpu_into(image, idr, bitrate, &mut output)?;
        Ok(output)
    }

    /// Append completed units in delivery order.
    pub fn encode_gpu_into(
        &mut self,
        image: &GpuImage,
        idr: bool,
        bitrate: u32,
        output: &mut Vec<Encoded>,
    ) -> Result<()> {
        if bitrate > 0 {
            self.kbps = bitrate;
        }
        // One more than is welcome: a sick encoder must not collect the capture's pictures.
        if self.worker.backlog() <= self.backlog_limit() {
            let now = Instant::now();
            let rollover = (self.plan.codec == plan::Codec::Hevc && !self.keyframe_pending())
                .then(|| butterpollo_media_policy::ltr::hevc_rollover_frames(self.repeat));
            let idr = self.worker.submit(
                Job {
                    image: image.clone(),
                    idr,
                    repeat: self.repeat,
                    kbps: self.kbps,
                    cap: self.cap,
                    cut: self.cut,
                    overlay: self.overlay.clone(),
                    metadata: self.metadata,
                    submitted: now,
                },
                rollover,
            )?;
            if idr || self.last_submitted.is_none() {
                self.keyframe = Some(self.next);
            }
            self.next += 1;
            self.last_submitted = Some(now);
        }
        self.poll_into(output)
    }

    pub fn encode(&mut self, image: &Image, idr: bool, bitrate: u32) -> Result<Vec<Encoded>> {
        ensure!(
            self.overlay.is_none(),
            "the couch menu is only drawn into captured pictures"
        );
        let device = self
            .probe
            .as_ref()
            .context("this encoder takes captured pictures")?;
        let picture = GpuImage::upload(device, image)?;
        let mut done = self.encode_gpu(&picture, idr, bitrate)?;
        // Probes count the pictures they give, not the time an encoder takes for one.
        done.extend(self.finish()?);
        if self.plan.codec == plan::Codec::Hevc {
            // Profile names alone are not evidence of a working hardware format.
            for picture in done.iter().filter(|picture| picture.idr) {
                let sps = butterpollo_media_policy::dvr::nal::units(&picture.bytes)
                    .find_map(butterpollo_media_policy::dvr::nal::hevc_sps)
                    .context("the HEVC encoder gave no readable sequence header")?;
                let depth = if self.plan.ten_bit { 10 } else { 8 };
                ensure!(
                    sps.chroma_format_idc == if self.plan.yuv444 { 3 } else { 1 }
                        && sps.bit_depth_luma == depth
                        && sps.bit_depth_chroma == depth
                        && (self.plan.matrix != plan::Matrix::Pq
                            || sps.colour.description == Some((9, 16, 9))),
                    "the Mac's HEVC encoder changed the requested colour format"
                );
            }
        }
        Ok(done)
    }

    /// The colour conversion runs on the media engine or the GPU, never on the CPU.
    pub fn converts_on_compute(&self) -> bool {
        true
    }

    pub fn compute_fell_back(&self) -> bool {
        false
    }

    pub fn accepts_gpu_device(&self, image: &GpuImage) -> bool {
        self.matches_capture_device(image) && convert::takes(self.plan.matrix, image)
    }

    pub fn matches_capture_device(&self, image: &GpuImage) -> bool {
        self.device == image.gpu.key()
    }

    pub fn pending(&self) -> bool {
        self.worker.pending()
    }

    pub fn output_event(&self) -> Option<&crate::timing::Signal> {
        self.worker.arm();
        Some(self.worker.signal())
    }

    pub fn output_held(&self) -> bool {
        false
    }

    pub fn poll_blocks(&self) -> bool {
        false
    }

    pub fn last_submitted(&self) -> Option<Instant> {
        self.last_submitted
    }

    pub fn take_dropped(&mut self) -> bool {
        false
    }

    pub fn backlog(&self) -> usize {
        self.worker.backlog()
    }

    /// Low-latency control takes one picture at a time, and the next claim waits for it: it is
    /// then the newest. The other overlaps two, or 4K at 120 pictures a second would not fit.
    pub fn backlog_limit(&self) -> usize {
        match self.plan.control {
            Control::Bounded => 1,
            Control::Streaming => 2,
        }
    }

    /// One while a keyframe is under way: the picture after it would wait, and age, until all of
    /// the keyframe is sent.
    pub fn recovery_backlog_limit(&self) -> usize {
        if self.keyframe_pending() {
            1
        } else {
            self.backlog_limit()
        }
    }

    fn keyframe_pending(&self) -> bool {
        self.keyframe
            .is_some_and(|number| self.next - number <= self.backlog() as u64)
    }

    pub fn recovery_lead(&self) -> Option<Duration> {
        None
    }

    pub fn input_pending(&self) -> bool {
        false
    }

    pub fn log_stall(&self) {
        tracing::warn!(
            backend = self.backend(),
            in_flight = self.worker.backlog(),
            next_frame = self.next,
            last_submitted_ms = ?self.last_submitted.map(|at| at.elapsed().as_millis()),
            "the encoder does not answer"
        );
    }

    /// The media engine is not a device that can be lost: a session that ends is an ordinary
    /// error, which costs a new encoder and leaves the capture alone.
    pub fn device_removed(&self) -> Option<crate::device_loss::DeviceLost> {
        None
    }

    pub fn adapter(&self) -> Option<&str> {
        Some(&self.adapter)
    }

    pub fn capability(&self, _name: &str) -> Option<i64> {
        None
    }

    pub fn backend(&self) -> &'static str {
        "videotoolbox"
    }

    pub fn supports_invalidation(&self) -> bool {
        self.ltr
    }

    pub fn invalidate_ref_frames(&mut self, first: u64, last: u64) -> bool {
        self.ltr && self.worker.repair(first, last)
    }

    pub fn acknowledge_references(&mut self, repair: &butterpollo_media_policy::ltr::Repair) {
        if self.ltr && !repair.confirmed.is_empty() {
            self.worker.acknowledge(repair);
        }
    }

    pub fn needs_recovery_confirmation(&self) -> bool {
        self.ltr
    }

    pub fn poll(&mut self) -> Result<Vec<Encoded>> {
        self.worker.take()
    }

    pub fn poll_into(&mut self, output: &mut Vec<Encoded>) -> Result<()> {
        self.worker.take_into(output)
    }

    /// Waits for the pictures still on their way.
    pub fn finish(&mut self) -> Result<Vec<Encoded>> {
        self.worker.finish()
    }

    /// VideoToolbox gives whole pictures only.
    pub fn slice_delivery(&self) -> u8 {
        0
    }

    pub fn join_slices(&mut self) {}

    pub fn set_next_frame(&mut self, frame: u64) {
        self.next = frame;
        if self.ltr {
            self.worker.restart(self.next);
        }
    }

    /// Draws the couch menu's panel into the next pictures, or stops.
    pub fn set_overlay(&mut self, overlay: Option<Overlay>) {
        self.overlay = overlay;
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn set_focus(&mut self, settings: Option<FocusSettings>) -> Result<()> {
        if settings.is_some() {
            bail!("encoder focus: {FOCUS}");
        }
        Ok(())
    }

    pub fn focus_needs_new_encoder(&self) -> bool {
        false
    }

    pub fn set_focus_verify(&mut self, _every: Option<u32>) {}

    pub fn focus_stats(&self) -> Result<encoder_focus::Stats, encoder_focus::Reason> {
        Err(encoder_focus::Reason::CodecUnsupported)
    }

    pub fn take_focus_failure(&mut self) -> Option<anyhow::Error> {
        None
    }

    pub fn probe_focus(&mut self) -> Result<encoder_focus::Support> {
        Ok(encoder_focus::Support::Unsupported {
            reason: encoder_focus::Reason::CodecUnsupported,
            message: FOCUS.into(),
        })
    }
}

#[cfg(test)]
mod tests;
