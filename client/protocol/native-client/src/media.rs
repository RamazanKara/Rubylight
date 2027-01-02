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
    last_clock_sync_seq: Option<u32>,
    pub(crate) last_us: u64,
    pub(crate) picture_us: u64,
    path_end: u64,
    pub(crate) collision: bool,
}

fn unique(opener: &Opener) -> bool {
    opener
        .ids()
        .enumerate()
        .all(|(i, id)| !opener.ids().take(i).any(|before| before == id))
}

impl Receiver {
    pub fn new(opener: Opener) -> Self {
        Self {
            collision: !unique(&opener),
            opener,
            arrivals: Arrivals::default(),
            clock: ClockSync::default(),
            last_clock_sync_seq: None,
            last_us: 0,
            picture_us: 0,
            path_end: 0,
        }
    }

    fn authenticated<'a>(
        &mut self,
        packet: &'a mut [u8],
    ) -> Option<rubylight_wire::native_media::Opened<'a>> {
        if self.collision {
            return None;
        }
        let opened = self.opener.open(packet).ok()?;
        if opened.moved && !unique(&self.opener) {
            self.collision = true;
            return None;
        }
        Some(opened)
    }

    pub fn open<'a>(&mut self, packet: &'a mut [u8], now: u64) -> Option<(PartHead, Part<'a>)> {
        let opened = self.authenticated(packet)?;
        let (head, part) = Part::decode(opened.part, Side::Host)?;
        // Pictures can still arrive after the NAT lost the control port.
        if matches!(part, Part::Shard(..)) {
            self.picture_us = self.picture_us.max(now);
        } else {
            self.last_us = self.last_us.max(now);
        }
        self.arrivals.packet(opened.sequence, now);
        if let Part::Clock(clock) = part
            && head.flags & datagram::CLOCK_ANSWER != 0
        {
            let sequence = self.clock.take_answer(clock, now)?;
            self.last_clock_sync_seq = sequence;
        }
        Some((head, part))
    }

    pub(crate) fn take_clock_sync_seq(&mut self) -> Option<u32> {
        self.last_clock_sync_seq.take()
    }

    pub(crate) fn path(&mut self, packet: &mut [u8]) -> Option<(u64, datagram::Path)> {
        let opened = self.authenticated(packet)?;
        if !opened.may_answer_path(false) {
            return None;
        }
        let (_, Part::Path(path)) = Part::decode(opened.part, Side::Host)? else {
            return None;
        };
        self.path_end = self.path_end.max(opened.sequence + 1);
        Some((opened.counter, path))
    }

    pub(crate) fn reset_path(&mut self) {
        self.arrivals.reset_path(self.path_end);
        self.clock = ClockSync::default();
        self.last_clock_sync_seq = None;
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

    /// Build a periodic feedback datagram for an audio-only (`role::SPEAKERS`) session.
    pub fn sound_feedback(&mut self, audio: TrackState, now: u64, out: &mut Vec<u8>) -> bool {
        if !self.arrivals.due(now) {
            return false;
        }
        self.arrivals.start_sound(audio);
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
