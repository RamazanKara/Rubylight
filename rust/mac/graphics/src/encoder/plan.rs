//! What a stream asks of VideoToolbox, or why it can't have it.

use super::{NotOnThisGpu, SizeTooLarge};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_media_policy::{encoder_policy, rtsp::Negotiated};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
    /// The largest picture of the codec's highest level that Apple's encoders take.
    fn largest(self) -> (u32, u32) {
        match self {
            Self::H264 => (4096, 4096),
            Self::Hevc | Self::Av1 => (8192, 8192),
        }
    }
}

/// How VideoToolbox controls the size of pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    /// Low-latency rate control. It keeps to the bitrate and takes a floor for the quantizer
    /// that holds from the very next picture, which is what bounds keyframes. It works on one
    /// picture at a time.
    Bounded,
    /// The ordinary real-time control. It works on several pictures at once, so it carries sizes
    /// and rates the other one falls behind at. Its keyframes only partly follow the bitrate.
    Streaming,
}

/// Low-latency control took 7.3 ms for 2560x1440 and 15.2 ms for 3840x2160 on an M6, one picture
/// at a time: about 500 million pixels a second. Beyond this many it has too little time in
/// reserve for slower chips and busy moments. H.264 at 4K120 got no picture out of it at all.
const BOUNDED_PIXELS_PER_SECOND: u64 = 300_000_000;
/// The same for HEVC up to 60 fps, where [`Plan::throughput`] makes it faster: 9 to 10 ms for
/// 3840x2160 on an M5. There the ordinary control went from 9 to 20 ms and more within a minute of
/// short movements, rests and a film.
const FAST_BOUNDED_PIXELS_PER_SECOND: u64 = 500_000_000;

/// The pictures a second that [`Control::Streaming`] is told to expect. macOS gives the media engine
/// its full speed for three seconds' worth of pictures at the expected rate, then only what the
/// stream needs: with twice the stream's rate that was the seventh second, and a 10-bit picture of
/// 3200x2080 took 29 ms instead of 10 from then on. At this rate it should be 180,000 pictures, 50
/// minutes at 60 fps. The size of pictures and the level in the stream stay as they are.
const KEEPS_FAST: f64 = 60_000.;
/// Whether macOS takes pictures at that rate. Measured on an M5 with macOS 27 only. At 10,000
/// low-latency control gives the first picture and leaves the others out, without an error.
pub(super) static TAKES_FAST: AtomicBool = AtomicBool::new(true);

/// For every encoder from now on, until the host starts again. Without the high rate the ordinary
/// control expects twice the stream's, as it did before.
pub(super) fn give_up_fast() {
    if TAKES_FAST.swap(false, Ordering::Relaxed) {
        tracing::warn!(
            "macOS gives no picture at the rate that keeps the video encoder fast; it may slow down after six seconds of motion"
        );
    }
}
/// Low-latency control leaves the media engine fast from this size on.
const STAYS_FAST: u32 = 1920 * 1080;
/// The most macroblocks a second it is told to expect. Near the 2,073,600 of H.264's level 5.2 it
/// left out pictures after a keyframe at 20 Mbps, and beyond them it gave no H.264 at all. At
/// 10 Mbps up to three are left out with less, too.
const MOST_EXPECTED: f64 = 1_800_000.;
/// What H.264's level 4.2 allows. Many devices for 1080p60 stop there.
const LEVEL_4_2: f64 = 522_240.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Matrix {
    Bt601,
    Bt709,
    Pq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub rate_millihz: u32,
    pub kbps: u32,
    pub matrix: Matrix,
    pub ten_bit: bool,
    pub yuv444: bool,
    pub full_range: bool,
    /// The most pictures the client keeps to refer to; 0 when it set no limit.
    pub references: u32,
    pub control: Control,
}

fn refuse<T>(reason: &str) -> Result<T> {
    Err(NotOnThisGpu(reason.into()).into())
}

impl Plan {
    pub fn can_repair(&self) -> bool {
        self.codec == Codec::Hevc && self.control == Control::Bounded && self.references != 1
    }

    /// From 0.05 bits per pixel at the reduced bitrate, QP 35 gave smaller
    /// 10-bit HEVC keyframes than the former rate hint. Below that, or
    /// with a tight packet budget, a sharper start can delay the next picture.
    pub fn sharpen_start(&self, kbps: u32, cap: u64) -> bool {
        let pixels = f64::from(self.width) * f64::from(self.height);
        self.control == Control::Streaming
            && self.codec == Codec::Hevc
            && self.ten_bit
            && !self.yuv444
            && f64::from(kbps) * 1000. >= pixels * self.fps() * 0.05
            && cap as f64 * 8. >= pixels * 0.7
    }

    pub(super) fn native_capture(self) -> Option<crate::capture::Yuv420> {
        // ScreenCaptureKit still attaches BT.709 primaries when asked for a
        // BT.601 matrix. The encoder would have to convert the colours again.
        (!self.ten_bit && !self.yuv444 && !self.full_range && self.matrix == Matrix::Bt709)
            .then_some(crate::capture::Yuv420 {
                size: (self.width, self.height),
            })
    }

    pub fn new(stream: &Negotiated, tuning: &Config) -> Result<Self> {
        let codec = match stream.codec {
            0 => Codec::H264,
            1 => Codec::Hevc,
            2 => Codec::Av1,
            _ => {
                return refuse(
                    "PyroWave isn't available on macOS. Choose HEVC or H.264 on the device.",
                );
            }
        };
        if let named @ ("amf" | "nvenc" | "qsv") =
            encoder_policy::canonical_name(tuning.get("encoder", "auto"))
        {
            anyhow::bail!(
                "The encoder setting asks for {named}, but a Mac encodes with VideoToolbox. Set the encoder to Automatic."
            );
        }
        if stream.chroma_packing != 0 {
            return refuse("Choose native 4:4:4 instead of packed colour on the device.");
        }
        if codec != Codec::Hevc && (stream.ten_bit() || stream.yuv444) {
            return refuse("Choose HEVC for 10-bit or 4:4:4 video on a Mac.");
        }
        if stream.hlg() {
            return refuse("Choose HDR10 on the device for a Mac host.");
        }
        // Nightjar asks for BT.2020 with HDR on, whatever comes of it: 10-bit SDR where the
        // display has no HDR, 8-bit where the codec has no HDR. macOS hands standard pictures over
        // in BT.709, and every client reads the colours from the stream itself, so BT.709 loses
        // nothing. The request stays as it is for a return to HDR.
        let matrix = match stream.color_matrix() {
            0 => Matrix::Bt601,
            2 if stream.hdr => Matrix::Pq,
            _ => Matrix::Bt709,
        };
        let (width, height) = stream.coded_size();
        let max = codec.largest();
        if width > max.0 || height > max.1 {
            return Err(SizeTooLarge {
                encoder: codec.name(),
                width,
                height,
                max: Some(max),
            }
            .into());
        }
        let rate_millihz = stream.fps_millihz().max(1000);
        let pixels = u64::from(width) * u64::from(height) * u64::from(rate_millihz) / 1000;
        Ok(Self {
            codec,
            width,
            height,
            rate_millihz,
            kbps: stream.bitrate_kbps.max(1),
            matrix,
            ten_bit: stream.ten_bit(),
            yuv444: stream.yuv444,
            full_range: stream.full_range(),
            references: stream.references,
            // With one picture in flight the M5 misses 1080p120 deadlines.
            // At low rates the same control discards up to three pictures
            // after each keyframe, even when submitted on time.
            control: if codec != Codec::Av1
                && !stream.ten_bit()
                && !stream.yuv444
                && pixels
                    <= if codec == Codec::Hevc && rate_millihz <= 60_000 {
                        FAST_BOUNDED_PIXELS_PER_SECOND
                    } else {
                        BOUNDED_PIXELS_PER_SECOND
                    }
                && !(rate_millihz > 60_000
                    && (stream.bitrate_kbps < 20_000 || pixels >= 240_000_000))
            {
                Control::Bounded
            } else {
                Control::Streaming
            },
        })
    }

    pub fn fps(&self) -> f64 {
        f64::from(self.rate_millihz) / 1000.
    }

    /// Whether low-latency control needs the media engine's faster mode to keep up.
    pub fn throughput(&self) -> bool {
        self.control == Control::Bounded
            && u64::from(self.width) * u64::from(self.height) * u64::from(self.rate_millihz) / 1000
                > BOUNDED_PIXELS_PER_SECOND
    }

    /// The rate to expect so that macOS does not slow the media engine down soon after the stream
    /// starts. On an M6 a picture then took twice as long: 14 ms at 2560x1440, and at 1728x1080
    /// too long for 120 fps. None where that does not happen, or would do harm. `fast` allows the
    /// ordinary control [`KEEPS_FAST`].
    pub fn hurried_fps(&self, fast: bool) -> Option<f64> {
        let twice = self.fps() * 2.;
        let macroblocks = f64::from(self.width.div_ceil(16) * self.height.div_ceil(16));
        match self.control {
            Control::Streaming if fast => Some(KEEPS_FAST),
            Control::Streaming => Some(twice),
            Control::Bounded if self.width * self.height >= STAYS_FAST => None,
            // Here it raises the level named in the stream.
            Control::Bounded
                if self.codec == Codec::H264 && macroblocks * self.fps() <= LEVEL_4_2 =>
            {
                None
            }
            Control::Bounded => Some(twice.min(MOST_EXPECTED / macroblocks)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_low_latency_hevc_with_room_for_references_can_repair() {
        let hevc = || Negotiated {
            codec: 1,
            ..Default::default()
        };
        let can = |stream| Plan::new(&stream, &Config::default()).unwrap().can_repair();
        assert!(can(hevc()));
        assert!(!can(Negotiated::default()));
        assert!(!can(Negotiated { codec: 2, ..hevc() }));
        assert!(!can(Negotiated {
            references: 1,
            ..hevc()
        }));
        assert!(!can(Negotiated {
            yuv444: true,
            ..hevc()
        }));
        assert!(!can(Negotiated {
            hdr: true,
            ..hevc()
        }));
        assert!(!can(Negotiated {
            sdr_10bit: true,
            ..hevc()
        }));
        assert!(!can(Negotiated { fps: 120, ..hevc() }));
    }

    #[test]
    fn a_sharper_start_needs_room_at_the_keyframes_own_bitrate() {
        let stream = Negotiated {
            codec: 1,
            width: 3200,
            height: 2080,
            fps: 60,
            sdr_10bit: true,
            bitrate_kbps: 64_200,
            ..Negotiated::default()
        };
        let mut plan = Plan::new(&stream, &Config::default()).unwrap();
        assert!(plan.sharpen_start(20_949, 611_022));
        assert!(!plan.sharpen_start(19_000, 611_022));
        assert!(!plan.sharpen_start(20_949, 280_000));
        plan.yuv444 = true;
        assert!(!plan.sharpen_start(20_949, 611_022));
        plan.yuv444 = false;
        plan.codec = Codec::Av1;
        assert!(!plan.sharpen_start(20_949, 611_022));
        plan.codec = Codec::Hevc;
        plan.ten_bit = false;
        assert!(!plan.sharpen_start(20_949, 611_022));
    }
}
