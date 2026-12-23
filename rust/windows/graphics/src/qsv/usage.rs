//! How much of its bitrate the encoder really uses, for one line in the log.
//!
//! At a constant bitrate Intel's encoder fills up what a picture leaves over with zero bytes, and
//! those are sent too. So a stream can show 60 Mbps while its pictures have two and look blurred. A
//! driver may also run at another rate than the one it was opened with. Neither shows elsewhere.

use butterpollo_media_policy::rtsp::Negotiated;

const SECONDS: u32 = 10;

#[derive(Default)]
pub(super) struct Usage {
    pictures: u32,
    /// Bytes the encoder wrote, and those of them that are picture.
    written: u64,
    real: u64,
    told: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Far {
    pub(super) written_kbps: u32,
    pub(super) picture_kbps: u32,
}

impl Usage {
    /// The encoder opened again. The line comes once a stream all the same.
    pub(super) fn begin(&mut self) {
        *self = Self {
            told: self.told,
            ..Self::default()
        };
    }

    /// What the last seconds came to, if that is far from `applied_kbps` though the pictures had
    /// something to show: a still desktop needs next to nothing.
    pub(super) fn picture(
        &mut self,
        bytes: &[u8],
        coded: &Negotiated,
        applied_kbps: u32,
    ) -> Option<Far> {
        if self.told {
            return None;
        }
        self.pictures += 1;
        self.written += bytes.len() as u64;
        self.real += without_padding(bytes) as u64;
        let pictures = SECONDS * coded.fps_millihz().div_ceil(1000).max(1);
        if self.pictures < pictures {
            return None;
        }
        let kbps = |bytes: u64| {
            let bits = bytes * 8 * u64::from(coded.fps_millihz());
            (bits / (u64::from(pictures) * 1_000_000)) as u32
        };
        let (written_kbps, picture_kbps) = (kbps(self.written), kbps(self.real));
        let shows_something =
            self.real * 1000 >= u64::from(pictures) * u64::from(coded.width * coded.height);
        self.begin();
        let (applied, written) = (u64::from(applied_kbps), u64::from(written_kbps));
        let another_rate = written * 4 > applied * 5;
        let unused = shows_something && u64::from(picture_kbps) * 2 < applied;
        self.told = another_rate || unused;
        self.told.then_some(Far {
            written_kbps,
            picture_kbps,
        })
    }
}

/// How long the picture is without the zero bytes after it. None ends in one itself.
fn without_padding(bytes: &[u8]) -> usize {
    let zeros = bytes
        .rchunks_exact(16)
        .take_while(|chunk| **chunk == [0; 16])
        .count();
    let rest = &bytes[..bytes.len() - zeros * 16];
    rest.iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream() -> Negotiated {
        Negotiated {
            width: 854,
            height: 480,
            fps: 60,
            ..Default::default()
        }
    }

    fn written(real: usize, all: usize) -> Vec<u8> {
        let mut bytes = vec![7; real];
        bytes.resize(all, 0);
        bytes
    }

    /// The pictures of one stream until a line comes, at most a minute.
    fn told(usage: &mut Usage, bytes: &[u8], kbps: u32) -> Option<(u32, Far)> {
        (1..=3600).find_map(|picture| Some((picture, usage.picture(bytes, &stream(), kbps)?)))
    }

    #[test]
    fn a_stream_far_from_its_bitrate_is_told_once() {
        let far = |written_kbps, picture_kbps| Far {
            written_kbps,
            picture_kbps,
        };
        for (real, all, kbps, line) in [
            // 854x480 at 20 Mbps with a buffer of two pictures: 5 % picture, the rest padding.
            (2_100, 41_666, 20_000, Some(far(19_999, 1_008))),
            // As it should be, with little and with no padding.
            (30_000, 41_666, 20_000, None),
            (41_666, 41_666, 20_000, None),
            // A driver that goes on at 63 Mbps, or at 4.8.
            (120_000, 131_250, 15_000, Some(far(63_000, 57_600))),
            (9_000, 10_000, 63_000, Some(far(4_800, 4_320))),
            // A still desktop, padded or not.
            (90, 41_666, 20_000, None),
            (90, 90, 20_000, None),
        ] {
            let mut usage = Usage::default();
            let bytes = written(real, all);
            let case = format!("{real} of {all} at {kbps}");
            let line = line.map(|line| (600, line));
            assert_eq!(told(&mut usage, &bytes, kbps), line, "{case}");
            usage.begin();
            if line.is_some() {
                assert_eq!(told(&mut usage, &bytes, kbps), None, "{case}");
            }
        }
    }

    #[test]
    fn a_new_encoder_starts_to_count_again() {
        let mut usage = Usage::default();
        let bytes = written(2_100, 41_666);
        for _ in 0..599 {
            assert_eq!(usage.picture(&bytes, &stream(), 20_000), None);
        }
        usage.begin();
        assert_eq!(told(&mut usage, &bytes, 20_000).unwrap().0, 600);
    }

    #[test]
    fn padding_is_the_zero_bytes_at_the_end() {
        for (real, all) in [(0, 0), (0, 40), (1, 1), (1, 16), (17, 64), (33, 33)] {
            assert_eq!(without_padding(&written(real, all)), real, "{all}");
        }
        assert_eq!(without_padding(&[0, 0, 1, 0, 5, 0, 0]), 5);
    }
}
