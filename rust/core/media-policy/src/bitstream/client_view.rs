//! Whether a client that lost pictures can decode the next one.
//!
//! A repair from a long-term reference is only as good as the encoder's word: a driver that
//! ignores the reference it was given predicts from a picture the client never had, and nothing
//! but the picture's own header says so. [`ClientView`] follows two decoders by the headers
//! alone, one that gets every picture and one that gets what the client gets, and accepts a
//! picture only if both predict it from the same ones. Both hold the stream to the standard.
use super::{h264, hevc, rbsp::Result, rbsp::Unsupported};
use std::collections::VecDeque;

/// Pictures a loss may lie back. Reports come within a round trip, and HEVC repairs reach no
/// further than [`super::ORDER_WINDOW`].
const HISTORY: usize = 256;

enum Decoder {
    H264(h264::memory::Memory),
    Hevc(hevc::memory::Memory),
}

#[derive(Clone)]
enum State {
    H264(h264::memory::State),
    Hevc(hevc::memory::State),
}

impl Decoder {
    fn for_codec(codec: u8) -> Option<Self> {
        match codec {
            0 => Some(Self::H264(Default::default())),
            1 => Some(Self::Hevc(Default::default())),
            _ => None,
        }
    }
    fn decode(&mut self, frame: u64, bytes: &[u8]) -> Result<Vec<u64>> {
        match self {
            Self::H264(memory) => memory.decode(frame, bytes),
            Self::Hevc(memory) => memory.decode(frame, bytes),
        }
    }
    fn holds(&self, frame: u64) -> bool {
        match self {
            Self::H264(memory) => memory.holds(frame),
            Self::Hevc(memory) => memory.holds(frame),
        }
    }
    fn state(&self) -> State {
        match self {
            Self::H264(memory) => State::H264(memory.state.clone()),
            Self::Hevc(memory) => State::Hevc(memory.state.clone()),
        }
    }
    fn restore(&mut self, state: State) {
        match (self, state) {
            (Self::H264(memory), State::H264(state)) => memory.state = state,
            (Self::Hevc(memory), State::Hevc(state)) => memory.state = state,
            _ => unreachable!("one codec for a stream"),
        }
    }
}

pub struct ClientView {
    encoder: Decoder,
    client: Decoder,
    /// The client's memory after each wire frame it got.
    after: VecDeque<(u64, State)>,
}

impl ClientView {
    /// H.264 and HEVC. AV1 has no such headers here.
    pub fn for_codec(codec: u8) -> Option<Self> {
        Some(Self {
            encoder: Decoder::for_codec(codec)?,
            client: Decoder::for_codec(codec)?,
            after: VecDeque::new(),
        })
    }

    /// The client decoded nothing from wire frame `first` on. False if that lies too far back.
    pub fn missed(&mut self, first: u64) -> bool {
        while self.after.back().is_some_and(|(frame, _)| *frame >= first) {
            self.after.pop_back();
        }
        let Some((_, state)) = self.after.back() else {
            return false;
        };
        self.client.restore(state.clone());
        true
    }

    /// What [`super::PictureOrder::leave_out`] needs before the next picture.
    pub fn lost_orders(&self) -> Vec<i64> {
        match (&self.encoder, &self.client) {
            (Decoder::Hevc(encoder), Decoder::Hevc(client)) => encoder.beyond(client),
            _ => Vec::new(),
        }
    }

    /// Whether the encoder still keeps `frame` to repair from.
    pub fn kept(&self, frame: u64) -> bool {
        self.encoder.holds(frame)
    }

    /// Wire frame `frame`, as `encoded` and as `sent`. `named` is the one picture it may be
    /// predicted from. After an error only a keyframe goes on.
    pub fn picture(
        &mut self,
        frame: u64,
        encoded: &[u8],
        sent: &[u8],
        named: Option<u64>,
    ) -> Result<()> {
        let meant = self.encoder.decode(frame, encoded)?;
        if named.is_some_and(|named| meant.iter().any(|used| *used != named)) {
            return Err(Unsupported("predicted from another picture than asked for"));
        }
        if self.client.decode(frame, sent)? != meant {
            return Err(Unsupported("predicted from a picture the client lost"));
        }
        // A picture encoded again takes its number again.
        while self.after.back().is_some_and(|(last, _)| *last >= frame) {
            self.after.pop_back();
        }
        if self.after.len() == HISTORY {
            self.after.pop_front();
        }
        self.after.push_back((frame, self.client.state()));
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;
