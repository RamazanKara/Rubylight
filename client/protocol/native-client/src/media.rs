//! One authenticated receive window and feedback history for both sockets.
//! The caller owns the track receivers separately so repair never holds the opener.
mod audio;
mod block;
mod pieces;
mod reports;
mod video;

pub use audio::Audio;
use reports::Arrivals;
pub use reports::ClockSync;
use rubylight_native::wire::{
    datagram::{self, HEADER_BYTES, Part, PartHead, Side, TAG_BYTES, kind},
    feedback::TrackState,
};
use rubylight_wire::native_media::Opener;
pub use video::{Picture, Video};

pub struct Receiver {
    opener: Opener,
    arrivals: Arrivals,
    pub clock: ClockSync,
}

impl Receiver {
    pub fn new(opener: Opener) -> Self {
        Self {
            opener,
            arrivals: Arrivals::default(),
            clock: ClockSync::default(),
        }
    }

    pub fn open<'a>(&mut self, packet: &'a mut [u8], now: u64) -> Option<(PartHead, Part<'a>)> {
        let opened = self.opener.open(packet).ok()?;
        self.arrivals.packet(opened.sequence, now);
        let (head, part) = Part::decode(opened.part, Side::Host)?;
        if let Part::Clock(clock) = part
            && head.flags & datagram::CLOCK_ANSWER != 0
            && !self.clock.answer(clock, now)
        {
            return None;
        }
        Some((head, part))
    }

    /// Build a whole datagram ready for the connection's single sealer.
    pub fn feedback(
        &mut self,
        video: &mut Video,
        audio: Option<TrackState>,
        now: u64,
        out: &mut Vec<u8>,
    ) -> bool {
        video.expire(now);
        if !video.gap && !self.arrivals.due(now) {
            return false;
        }
        video.gap = false;
        let report = self.arrivals.start(video.state, audio);
        video.missing(&mut report.missing);
        out.clear();
        out.resize(HEADER_BYTES, 0);
        out.extend_from_slice(
            &PartHead {
                kind: kind::FEEDBACK,
                ..Default::default()
            }
            .encode(),
        );
        let flags = self.arrivals.write(now, out);
        out[HEADER_BYTES + 1] = flags;
        out.resize(out.len() + TAG_BYTES, 0);
        true
    }

    pub fn stop(&mut self) {
        self.opener.stop();
    }
}

#[cfg(test)]
mod tests;
