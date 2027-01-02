//! Whether the pictures of a native 10-bit 4:4:4 stream are converted for NVENC on the compute
//! queue, beside a game's own graphics work, instead of on the graphics queue. On by default.
//! Whatever goes wrong ends it for the encoder at hand, once and with a sentence for
//! the stream's warnings, and the pictures go on in the usual way.

use crate::rtsp::Negotiated;
use butterpollo_config::config::Config;

pub const SETTING: &str = "nvenc_cuda_444_compute";

/// Why a picture cannot be converted there, before anything is tried.
pub const NOT_SHARED: &str = "the captured picture cannot be shared for it";

/// The choice for one encoder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Beside {
    wanted: bool,
}

impl Beside {
    /// `coded` is what NVENC codes, and `packing` how the stream packs 4:4:4 into it. `allowed` is
    /// false while the stream keeps its conversion on the graphics queue after encoder failures.
    pub fn new(config: &Config, coded: &Negotiated, packing: u8, allowed: bool) -> Self {
        Self {
            wanted: allowed
                && coded.yuv444
                && coded.ten_bit()
                && packing == 0
                && config.boolean(SETTING, true),
        }
    }

    pub fn wanted(&self) -> bool {
        self.wanted
    }

    /// Back to the usual way for good. The sentence is there the first time only.
    pub fn stop(&mut self, reason: &str) -> Option<String> {
        std::mem::take(&mut self.wanted).then(|| {
            format!("NVIDIA NVENC went back to the usual way of preparing pictures for this 10-bit 4:4:4 stream ({reason}). The stream goes on. If this repeats, update the NVIDIA graphics driver or turn off “Prepare NVIDIA 10-bit 4:4:4 beside the game” in Settings.")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(hdr: bool) -> Negotiated {
        Negotiated {
            codec: 1,
            yuv444: true,
            hdr,
            sdr_10bit: !hdr,
            ..Default::default()
        }
    }

    fn on() -> Config {
        Config::parse(&format!("{SETTING} = true\n")).unwrap()
    }

    #[test]
    fn native_ten_bit_444_defaults_to_compute_unless_disabled_or_demoted() {
        let off = Config::parse(&format!("{SETTING} = false\n")).unwrap();
        for hdr in [false, true] {
            assert!(Beside::new(&Config::default(), &native(hdr), 0, true).wanted());
            assert!(!Beside::new(&off, &native(hdr), 0, true).wanted());
            assert!(Beside::new(&on(), &native(hdr), 0, true).wanted());
            assert!(!Beside::new(&on(), &native(hdr), 0, false).wanted());
        }
        assert_eq!(Beside::default().stop("anything"), None);
    }

    #[test]
    fn only_native_ten_bit_444_is_affected() {
        let eight_bit = Negotiated {
            sdr_10bit: false,
            ..native(false)
        };
        let subsampled = Negotiated {
            yuv444: false,
            ..native(true)
        };
        assert!(!Beside::new(&on(), &eight_bit, 0, true).wanted());
        assert!(!Beside::new(&on(), &subsampled, 0, true).wanted());
        assert!(!Beside::new(&on(), &native(true), 1, true).wanted());
    }

    #[test]
    fn it_stops_once_for_good_and_names_the_reason_and_the_setting() {
        let mut beside = Beside::new(&on(), &native(true), 0, true);
        let said = beside.stop("the driver refused the import").unwrap();
        assert!(said.contains("(the driver refused the import)"));
        assert!(said.contains(&label()), "{said}");
        assert!(!beside.wanted());
        assert_eq!(beside.stop("again"), None);
    }

    /// The setting's name in the console, which the warning sends people to.
    fn label() -> String {
        let settings = include_str!("../../config/settings.d/04-video-encoders.toml");
        let at = settings.find(&format!("key = \"{SETTING}\"\n")).unwrap();
        let line = settings[at..]
            .lines()
            .find_map(|line| line.strip_prefix("label = "));
        line.unwrap().trim_matches('"').to_owned()
    }
}
