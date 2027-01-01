//! Whether an HEVC client that lost pictures can decode the next one.
//!
//! A repair from a long-term reference is only as good as the encoder's word: a driver that
//! ignores the reference it was given predicts from a picture the client never had, and nothing
//! but the picture's own header says so. [`ClientView`] follows two decoders by the headers
//! alone, one that gets every picture and one that gets what the client gets, and accepts a
//! picture only if both predict it from the same ones. Both hold the stream to the standard.
use super::hevc::memory::{Memory, State};
use super::rbsp::{Result, Unsupported};
use std::collections::VecDeque;

/// Pictures a loss may lie back. Reports come within a round trip, and repairs reach no
/// further than [`super::ORDER_WINDOW`].
const HISTORY: usize = 256;

#[derive(Default)]
pub struct ClientView {
    encoder: Memory,
    client: Memory,
    /// The client's memory after each wire frame it got.
    after: VecDeque<(u64, State)>,
}

impl ClientView {
    /// The client decoded nothing from wire frame `first` on. False if that lies too far back.
    pub fn missed(&mut self, first: u64) -> bool {
        while self.after.back().is_some_and(|(frame, _)| *frame >= first) {
            self.after.pop_back();
        }
        let Some((_, state)) = self.after.back() else {
            return false;
        };
        self.client.state = state.clone();
        true
    }

    /// What [`super::PictureOrder::leave_out`] needs before the next picture.
    pub fn lost_orders(&self) -> Vec<i64> {
        self.encoder.beyond(&self.client)
    }

    /// Whether the encoder still keeps `frame` to repair from.
    pub fn kept(&self, frame: u64) -> bool {
        self.encoder.holds(frame)
    }

    /// Wire frame `frame`, as `encoded` and as `sent`. `named` is the one picture it may be
    /// predicted from. Returns whether a reference was used at all. After an error
    /// only a keyframe goes on.
    pub fn picture(
        &mut self,
        frame: u64,
        encoded: &[u8],
        sent: &[u8],
        named: Option<u64>,
    ) -> Result<bool> {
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
        self.after.push_back((frame, self.client.state.clone()));
        Ok(!meant.is_empty())
    }
}

#[cfg(test)]
pub(super) mod tests;
