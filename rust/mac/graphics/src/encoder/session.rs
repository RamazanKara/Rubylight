//! One VideoToolbox compression session.

use super::{
    NotOnThisGpu,
    annexb::{self, Picture},
    convert,
    failure::check,
    limit,
    plan::{Codec, Control, Plan},
};
use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMSampleBuffer, CMTime, kCMTimeInvalid, kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::CVPixelBuffer;
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_DataRateLimits,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
    kVTCompressionPropertyKey_MinAllowedFrameQP, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_ReferenceBufferCount,
    kVTCompressionPropertyKey_TransferFunction, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_High_AutoLevel,
    kVTProfileLevel_HEVC_Main_AutoLevel, kVTProfileLevel_HEVC_Main10_AutoLevel,
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};
use std::{
    ptr::{NonNull, null_mut},
    sync::Arc,
    time::{Duration, Instant},
};

/// The longest gap between two pictures' times under [`Control::Streaming`]. By these times macOS
/// sets the media engine's speed: after 20 seconds with two pictures a second, each took more than
/// twice as long, also for seconds after the screen moved again. Films and games from 24 pictures
/// a second keep their true times.
const LONGEST_GAP: Duration = Duration::from_millis(50);

/// What became of a picture: `None` when the rate control left it out.
pub(super) type Answer = Result<Option<Picture>>;

pub(super) struct Session {
    raw: CFRetained<VTCompressionSession>,
    codec: Codec,
    control: Control,
    kbps: u32,
    floor: u8,
    burst_limit: Option<u32>,
    /// When the last picture was handed over.
    last: Instant,
    /// The time it was given, in microseconds.
    stamp: i64,
}

// SAFETY: VideoToolbox sessions may be used from any thread, and only the owner calls this one.
unsafe impl Send for Session {}

impl Session {
    pub fn open(plan: &Plan) -> Result<Self> {
        let yes = CFBoolean::new(true);
        // SAFETY: These are constant strings of VideoToolbox.
        let (hardware, bounded) = unsafe {
            (
                kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
                kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
            )
        };
        let specification = match plan.control {
            Control::Bounded => {
                CFDictionary::<CFString, CFType>::from_slices(&[hardware, bounded], &[yes, yes])
            }
            Control::Streaming => CFDictionary::from_slices(&[hardware], &[yes as &CFType]),
        };
        let mut raw = null_mut();
        // SAFETY: The specification has the documented types. Without a callback every picture
        // brings its own handler. `raw` receives a +1 reference.
        let raw = unsafe {
            let status = VTCompressionSession::create(
                None,
                plan.width as i32,
                plan.height as i32,
                match plan.codec {
                    Codec::H264 => kCMVideoCodecType_H264,
                    Codec::Hevc => kCMVideoCodecType_HEVC,
                    Codec::Av1 => objc2_core_media::kCMVideoCodecType_AV1,
                },
                Some(specification.as_opaque()),
                None,
                None,
                None,
                null_mut(),
                NonNull::from(&mut raw),
            );
            check(
                status,
                &format!("the {} encoder could not start", plan.codec.name()),
            )
            .map_err(|error| refusal(status, plan, error))?;
            CFRetained::from_raw(NonNull::new(raw).context("VideoToolbox gave no encoder")?)
        };
        let mut this = Self {
            raw,
            codec: plan.codec,
            control: plan.control,
            kbps: 0,
            floor: limit::FREE,
            burst_limit: None,
            last: Instant::now(),
            stamp: -1,
        };
        this.configure(plan)?;
        // SAFETY: The session is live.
        let status = unsafe { this.raw.prepare_to_encode_frames() };
        check(status, "the video encoder could not get ready")?;
        this.keep_fast(plan);
        Ok(this)
    }

    /// The session itself, to end it as macOS does when the Mac sleeps.
    #[cfg(test)]
    pub fn handle(&self) -> CFRetained<VTCompressionSession> {
        self.raw.clone()
    }

    fn configure(&mut self, plan: &Plan) -> Result<()> {
        let yes = CFBoolean::new(true);
        let colours = convert::signal(plan.matrix);
        let rate = CFNumber::new_f64(plan.fps());
        // SAFETY: Every key is a constant string, with a value of its documented type.
        unsafe {
            self.set(kVTCompressionPropertyKey_RealTime, yes)?;
            self.set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                CFBoolean::new(false),
            )?;
            // The real-time encoder publishes these profile names at runtime.
            // For AV1, let the hardware select a profile and verify the actual
            // sequence header before returning any bytes to the codec probe.
            if plan.codec != Codec::Av1 {
                let profile;
                self.set(
                    kVTCompressionPropertyKey_ProfileLevel,
                    match plan.codec {
                        Codec::H264 => kVTProfileLevel_H264_High_AutoLevel,
                        Codec::Hevc if plan.yuv444 => {
                            profile = CFString::from_str(if plan.ten_bit {
                                "HEVC_Main44410_AutoLevel"
                            } else {
                                "HEVC_Main444_AutoLevel"
                            });
                            &profile
                        }
                        Codec::Hevc if plan.ten_bit => kVTProfileLevel_HEVC_Main10_AutoLevel,
                        Codec::Hevc => kVTProfileLevel_HEVC_Main_AutoLevel,
                        Codec::Av1 => unreachable!(),
                    },
                )?;
            }
            self.set(kVTCompressionPropertyKey_ExpectedFrameRate, &rate)?;
            // Keyframes come only when the client needs one.
            self.set(
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                &CFNumber::new_i32(i32::MAX),
            )?;
            self.set(
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
                &CFNumber::new_f64(0.),
            )?;
            self.set(kVTCompressionPropertyKey_ColorPrimaries, colours.primaries)?;
            self.set(kVTCompressionPropertyKey_TransferFunction, colours.transfer)?;
            self.set(kVTCompressionPropertyKey_YCbCrMatrix, colours.matrix)?;
            if plan.references > 0
                && let Err(error) = self.set(
                    kVTCompressionPropertyKey_ReferenceBufferCount,
                    &CFNumber::new_i32(plan.references.min(16) as i32),
                )
            {
                // The real-time control has no such setting, and refers to one picture anyway.
                tracing::debug!(%error, "the encoder takes no limit on reference pictures");
            }
        }
        if plan.throughput() {
            // Apple does not document it. Without it this control is too slow for the size, and
            // `open` takes the ordinary one.
            self.set(
                &CFString::from_static_str("ThroughputMode"),
                &CFNumber::new_i32(5),
            )?;
        }
        self.set_kbps(plan.kbps)
    }

    /// Expecting more than the stream's rate keeps the media engine fast. It counts for the speed
    /// only between preparing the session and its first picture. Later it does nothing.
    fn keep_fast(&self, plan: &Plan) {
        let Some(rate) = plan.hurried_fps() else {
            return;
        };
        // SAFETY: The key is a constant string of VideoToolbox, for a number.
        let set = unsafe {
            self.set(
                kVTCompressionPropertyKey_ExpectedFrameRate,
                &CFNumber::new_f64(rate),
            )
        };
        if let Err(error) = set {
            tracing::warn!(%error, "macOS may slow the video encoder down");
        }
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<()> {
        // SAFETY: Callers pair each key with a value of its documented type.
        let status = unsafe { VTSessionSetProperty(&self.raw, key, Some(value)) };
        check(
            status,
            &format!("the video encoder refused its {key} setting"),
        )
    }

    /// Takes effect with the next picture, without a keyframe.
    pub fn set_kbps(&mut self, kbps: u32) -> Result<()> {
        let kbps = kbps.max(1);
        if self.kbps != kbps {
            let bits = CFNumber::new_i64(i64::from(kbps) * 1000);
            // SAFETY: The key is a constant string of VideoToolbox, for a number of bits.
            unsafe { self.set(kVTCompressionPropertyKey_AverageBitRate, &bits)? };
            self.kbps = kbps;
        }
        Ok(())
    }

    /// Do not reset the sliding window for a keyframe's temporary rate.
    /// Enabling the limit before a pause underuses the budget on 4K60 motion.
    pub fn limit_after_idle(&mut self, at: Instant, kbps: u32) {
        if self.codec != Codec::Hevc
            || self.burst_limit == Some(kbps)
            || (self.burst_limit.is_none()
                && at.saturating_duration_since(self.last) < Duration::from_millis(250))
        {
            return;
        }
        // 125 bytes per kilobit, with 20% headroom for motion and keyframes.
        let limit = CFArray::from_objects(&[
            &*CFNumber::new_i64(i64::from(kbps) * 150),
            &*CFNumber::new_f64(1.),
        ]);
        // SAFETY: VideoToolbox expects pairs of byte counts and seconds.
        let result = unsafe { self.set(kVTCompressionPropertyKey_DataRateLimits, &limit) };
        if let Err(error) = result {
            tracing::warn!(%error, "the encoder cannot limit bursts after still pictures");
        }
        self.burst_limit = Some(kbps);
    }

    /// The finest quantizer for the next pictures. Only [`Control::Bounded`] has it.
    pub fn set_floor(&mut self, floor: u8) -> Result<()> {
        if self.floor != floor && self.control == Control::Bounded {
            let value = CFNumber::new_i32(floor.into());
            // SAFETY: The key is a constant string of VideoToolbox, for a number.
            unsafe { self.set(kVTCompressionPropertyKey_MinAllowedFrameQP, &value)? };
            self.floor = floor;
        }
        Ok(())
    }

    /// Hands a picture over. `answer` is called on a thread of VideoToolbox; if the picture is
    /// lost it is dropped without a call.
    pub fn encode(
        &mut self,
        picture: &CVPixelBuffer,
        keyframe: bool,
        at: Instant,
        answer: impl Fn(Answer) + Send + Sync + 'static,
    ) -> Result<()> {
        // The rate control counts by these times, so a source below the stream's rate gets the
        // bits its missing pictures left, up to `LONGEST_GAP`. They must rise with every picture.
        self.stamp += step(self.control, at.saturating_duration_since(self.last));
        self.last = at;
        let options = keyframe.then(|| {
            // SAFETY: This is a constant string of VideoToolbox.
            let key = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
            CFDictionary::<CFString, CFType>::from_slices(&[key], &[CFBoolean::new(true)])
        });
        let codec = self.codec;
        let answer = Arc::new(answer);
        let refused = answer.clone();
        let handler = RcBlock::new(
            move |status: i32, flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
                // SAFETY: VideoToolbox passes a sample that lives as long as this call, or null.
                let sample = unsafe { sample.as_ref() };
                answer(check(status, "a picture could not be encoded").and_then(
                    |()| match sample {
                        Some(sample) if !flags.contains(VTEncodeInfoFlags::FrameDropped) => {
                            annexb::picture(sample, codec).map(Some)
                        }
                        _ => Ok(None),
                    },
                ));
            },
        );
        // SAFETY: The picture and options are live, and VideoToolbox retains what it keeps. The
        // block only holds what may be used and dropped on any thread.
        let status = unsafe {
            self.raw.encode_frame_with_output_handler(
                picture,
                CMTime::new(self.stamp, 1_000_000),
                kCMTimeInvalid,
                options.as_ref().map(|options| options.as_opaque()),
                null_mut(),
                RcBlock::as_ptr(&handler),
            )
        };
        check(status, "a picture could not be encoded").inspect_err(|error| {
            // Refused here and now, so the handler never runs.
            refused(Err(anyhow!("{error:#}")));
        })
    }
}

/// How much later than the last a picture is for VideoToolbox, in microseconds.
fn step(control: Control, gap: Duration) -> i64 {
    let gap = match control {
        Control::Bounded => gap,
        Control::Streaming => gap.min(LONGEST_GAP),
    };
    (gap.as_micros() as i64).max(1)
}

impl Drop for Session {
    fn drop(&mut self) {
        let began = Instant::now();
        // SAFETY: The session is live, and nothing uses it afterwards.
        unsafe { self.raw.invalidate() };
        if began.elapsed() > Duration::from_millis(100) {
            tracing::info!(
                ms = began.elapsed().as_millis(),
                "the video encoder closed slowly"
            );
        }
    }
}

/// VideoToolbox names a size or codec its hardware lacks only by a number.
fn refusal(status: i32, plan: &Plan, error: anyhow::Error) -> anyhow::Error {
    const NOT_FOUND: i32 = -12908;
    const PARAMETER: i32 = -12902;
    if matches!(status, NOT_FOUND | PARAMETER) {
        return error.context(NotOnThisGpu(format!(
            "This Mac's {} encoder can't take a {}x{} picture. Choose a lower resolution or another codec on the device.",
            plan.codec.name(),
            plan.width,
            plan.height
        )));
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_are_shortened_only_below_20_pictures_a_second() {
        let micros = Duration::from_micros;
        assert_eq!(step(Control::Streaming, micros(8_333)), 8_333);
        assert_eq!(step(Control::Streaming, micros(41_667)), 41_667);
        assert_eq!(step(Control::Streaming, micros(500_000)), 50_000);
        assert_eq!(step(Control::Bounded, micros(500_000)), 500_000);
        assert_eq!(step(Control::Streaming, Duration::ZERO), 1);
    }
}
