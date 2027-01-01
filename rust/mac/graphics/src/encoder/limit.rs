//! Holds keyframes and scene cuts to the size the network has room for.
//!
//! VideoToolbox takes no limit for one picture. Its low-latency control takes a floor for the
//! quantizer instead, which works at once: this chooses that floor from what the last keyframe
//! cost, and says when a picture still came out too large and has to be encoded again.

/// H.264 and HEVC go up to 51. Beyond this a picture is a blur, and hardly any smaller.
const COARSEST: f64 = 44.;
/// No floor: the encoder chooses alone.
pub(super) const FREE: u8 = 1;
/// Quantizer steps that halve a picture, as the next keyframe is estimated from the last. On
/// detailed pictures it was 2 to 5.
const HALVES: f64 = 5.;
/// The same towards a finer keyframe, until two sizes of one picture told it for this content.
/// A low one: too fine a guess costs an encode.
const DOUBLES: f64 = 3.;
/// The same for a picture that is encoded again, by attempt. The first is careful not to make
/// the picture worse than it has to be, the last has to fit.
const HALVES_AGAIN: [f64; RETRIES as usize] = [4., 6.];
/// How far the floor for inter pictures sinks with each. After a large keyframe the encoder saves
/// with nearly empty pictures, which say nothing about the content. When the floor sank faster,
/// HEVC then refined the whole picture at once, at twelve times its share.
///
/// It is passed on in whole steps, so with every second picture.
const SHARPENS: f64 = 0.5;
/// The same with more than `FAST` pictures a second, so with every third: one with a new floor
/// takes VideoToolbox 3 ms longer, and there is hardly time for that.
const SHARPENS_FAST: f64 = 0.34;
const FAST: f64 = 75.;
/// Below this the floor is lifted, and left alone until the next keyframe.
const LIFTED: f64 = 8.;
/// Inter pictures between two that are made again as keyframes. A keyframe leads to more large
/// pictures after it, so without a pause one could lead to the next for as long as a scene lasts.
const PAUSE: u32 = 30;
/// A very detailed 1080p keyframe took 1.4 bits a pixel at quantizer 25.
const DETAILED: (f64, f64) = (25., 1.4);
/// Attempts after the first for one picture. Each costs a whole encode.
pub(super) const RETRIES: u32 = 2;
/// A keyframe this far over the limit is cheaper to send than to encode again.
const KEY_SLACK: f64 = 1.25;
/// An inter picture is made again as a keyframe only when that saves more than the encode costs.
const INTER_SLACK: u64 = 2;

pub(super) struct Limit {
    pixels: f64,
    /// How far `inter` sinks with each picture.
    sharpens: f64,
    /// The floor and the size of the last keyframe.
    key: Option<(f64, f64)>,
    /// Quantizer steps that halved a keyframe of this content.
    halves: Option<f64>,
    /// The floor for the next inter picture. After a coarse keyframe the encoder believes it has
    /// bits to spare and would spend them all on one picture, up to seven times its share.
    inter: f64,
    /// What of it the encoder was told.
    held: f64,
    /// Pictures since an inter picture was made again.
    since: u32,
}

impl Limit {
    pub fn new(width: u32, height: u32, fps: f64) -> Self {
        Self {
            pixels: f64::from(width) * f64::from(height),
            sharpens: if fps > FAST { SHARPENS_FAST } else { SHARPENS },
            key: None,
            halves: None,
            inter: f64::from(FREE),
            held: f64::from(FREE),
            since: PAUSE,
        }
    }

    /// The floor for the next picture; `cap` is the most bytes it should take.
    pub fn floor(&self, key: bool, cap: Option<u64>) -> u8 {
        let Some(cap) = cap.filter(|&cap| cap > 0) else {
            return FREE;
        };
        if !key {
            return whole(self.held);
        }
        let cap = cap as f64;
        whole(match self.key {
            Some((floor, bytes)) => {
                let over = (bytes / (0.9 * cap)).log2();
                floor
                    + over
                        * if over > 0. {
                            HALVES
                        } else {
                            self.halves.unwrap_or(DOUBLES)
                        }
            }
            // Nothing is known of the content yet. Most is far simpler than this estimate, so
            // it may be twice too large before the first picture is made worse for it.
            None => {
                let bytes = DETAILED.1 * self.pixels / 8.;
                DETAILED.0 + HALVES * (bytes / (2. * cap)).log2()
            }
        })
    }

    /// The floor to encode the picture again with, as a keyframe, if `bytes` is too much.
    /// `attempt` counts from 0, `cut` is the host's bound for an inter picture, 0 when it has none.
    pub fn again(
        &mut self,
        attempt: u32,
        key: bool,
        floor: u8,
        bytes: u64,
        cap: Option<u64>,
        cut: u64,
    ) -> Option<u8> {
        let steps = *HALVES_AGAIN.get(attempt as usize)?;
        let cap = cap.filter(|&cap| cap > 0)?;
        let over = if key {
            bytes as f64 > cap as f64 * KEY_SLACK
        } else {
            self.since >= PAUSE && bytes > if cut > 0 { cut } else { cap * INTER_SLACK }
        };
        if !over {
            return None;
        }
        let cap = if key { cap } else { cap / 2 };
        // A low floor did nothing: the encoder's own choice was coarser, about this much.
        let from = f64::from(floor).max(22.);
        let next = whole(from + (steps * (bytes as f64 / (0.85 * cap as f64)).log2()).max(2.));
        if next <= floor {
            return None;
        }
        if !key {
            self.since = 0;
        }
        Some(next)
    }

    /// Learns from two sizes of one keyframe, each with its floor.
    pub fn compared(&mut self, large: (u8, u64), small: (u8, u64)) {
        let halvings = (large.1.max(1) as f64 / small.1.max(1) as f64).log2();
        if halvings > 0.5 && small.0 > large.0 {
            self.halves = Some((f64::from(small.0 - large.0) / halvings).clamp(1., 6.));
        }
    }

    /// Learns from a picture that is sent. `room` is the most bytes an inter picture should take.
    pub fn sent(&mut self, key: bool, floor: u8, bytes: u64, room: Option<u64>) {
        let floor = f64::from(floor);
        self.since = self.since.saturating_add(1);
        if key {
            self.key = Some((floor, bytes.max(1) as f64));
            (self.inter, self.held) = (floor, floor);
        } else if self.held > f64::from(FREE) {
            let room = room.map_or(f64::MAX, |room| room.max(1) as f64);
            let over = (bytes.max(1) as f64 / room).log2();
            if over > 0. {
                self.inter = (self.held + DOUBLES * over).min(COARSEST);
            } else {
                self.inter -= self.sharpens;
            }
            if self.inter < LIFTED {
                self.held = f64::from(FREE);
            } else if (self.inter - self.held).abs() >= 1. {
                self.held = self.inter;
            }
        }
    }
}

fn whole(floor: f64) -> u8 {
    floor.ceil().clamp(f64::from(FREE), COARSEST) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An encoder whose pictures halve every `step`, from `bytes` at quantizer 25, and that
    /// would choose quantizer `own` by itself.
    struct Model {
        bytes: f64,
        step: f64,
        own: u8,
    }
    impl Model {
        fn encode(&self, floor: u8) -> u64 {
            let quantizer = f64::from(floor.max(self.own));
            (self.bytes * 2f64.powf((25. - quantizer) / self.step)) as u64
        }
        fn key(&self, limit: &mut Limit, cap: u64) -> (u64, u32) {
            let mut floor = limit.floor(true, Some(cap));
            let mut tries = 0;
            let mut before = None;
            loop {
                let bytes = self.encode(floor);
                if let Some(large) = before.take() {
                    limit.compared(large, (floor, bytes));
                }
                if let Some(next) = limit.again(tries, true, floor, bytes, Some(cap), 0) {
                    before = Some((floor, bytes));
                    (floor, tries) = (next, tries + 1);
                    continue;
                }
                limit.sent(true, floor, bytes, Some(cap / 2));
                return (bytes, tries);
            }
        }
    }

    #[test]
    fn keyframes_keep_to_the_cap_on_any_content() {
        for step in [2., 3., 4.5, 6.] {
            for bytes in [30_000., 120_000., 360_000., 700_000.] {
                for cap in [84_000, 170_000, 336_000] {
                    let model = Model {
                        bytes,
                        step,
                        own: 23,
                    };
                    let mut limit = Limit::new(1920, 1080, 120.);
                    for _ in 0..5 {
                        let (size, _) = model.key(&mut limit, cap);
                        assert!(
                            size as f64 <= cap as f64 * KEY_SLACK,
                            "{size} over {cap} ({bytes} bytes, {step})"
                        );
                    }
                    // Learnt by now: no picture is made twice.
                    assert_eq!(model.key(&mut limit, cap).1, 0);
                }
            }
        }
    }

    #[test]
    fn simple_pictures_are_left_to_the_encoder() {
        let model = Model {
            bytes: 20_000.,
            step: 5.,
            own: 23,
        };
        let mut limit = Limit::new(1920, 1080, 120.);
        for _ in 0..3 {
            let (_, tries) = model.key(&mut limit, 300_000);
            assert_eq!(tries, 0);
        }
        assert_eq!(limit.floor(true, Some(300_000)), FREE);
        // Without a limit from the host nothing is held back.
        assert_eq!(limit.floor(true, None), FREE);
        assert_eq!(limit.again(0, true, 1, 9_000_000, None, 0), None);
    }

    #[test]
    fn pictures_after_a_coarse_keyframe_sharpen_slowly() {
        let mut limit = Limit::new(1920, 1080, 120.);
        let cap = Some(84_000);
        limit.sent(true, 32, 80_000, cap.map(|cap| cap / 2));
        assert_eq!(limit.floor(false, cap), 32);
        // Nearly empty pictures are no sign that the next will be small too.
        for _ in 0..8 {
            limit.sent(false, 32, 500, cap.map(|cap| cap / 2));
        }
        assert!((29..=31).contains(&limit.floor(false, cap)));
        // A large one makes the next coarser at once, by as much as it was over.
        limit.sent(false, 30, 168_000, cap.map(|cap| cap / 2));
        assert!(limit.floor(false, cap) >= 36);
        for _ in 0..200 {
            limit.sent(false, 1, 500, cap.map(|cap| cap / 2));
        }
        assert_eq!(limit.floor(false, cap), FREE);
    }

    #[test]
    fn a_scene_cut_is_made_again_only_past_its_bound() {
        let mut limit = Limit::new(1920, 1080, 120.);
        let cap = Some(100_000);
        assert_eq!(limit.again(0, false, 1, 190_000, cap, 0), None);
        assert_eq!(limit.again(0, false, 1, 140_000, cap, 150_000), None);
        assert!(limit.again(0, false, 1, 160_000, cap, 150_000).is_some());
        assert!(
            Limit::new(1920, 1080, 120.)
                .again(0, false, 1, 210_000, cap, 0)
                .is_some()
        );
    }

    #[test]
    fn one_picture_made_again_does_not_lead_to_the_next() {
        let mut limit = Limit::new(1920, 1080, 120.);
        let cap = Some(100_000);
        assert!(limit.again(0, false, 1, 900_000, cap, 0).is_some());
        // Its keyframe may still be made again, or it would not fit.
        assert!(limit.again(1, true, 30, 200_000, cap, 0).is_some());
        limit.sent(true, 36, 90_000, cap.map(|cap| cap / 2));
        for _ in 1..PAUSE {
            assert_eq!(limit.again(0, false, 1, 900_000, cap, 0), None);
            limit.sent(false, 1, 900_000, cap.map(|cap| cap / 2));
        }
        assert!(limit.again(0, false, 1, 900_000, cap, 0).is_some());
    }
}
