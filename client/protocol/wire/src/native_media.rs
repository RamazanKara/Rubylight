//! Sealing and opening of the native protocol's datagrams
//! ([`rubylight_protocol::native::datagram`]), for one packet and for a batch.
//!
//! Everything comes from 32 bytes that both ends export from their TLS connection
//! ([`EXPORTER_LABEL`], [`exporter_context`]): a secret per direction, from it a key and nonce base
//! for every [`MEDIA_KEY_PACKETS`] datagrams and the connection ids, and the name of the
//! connection for its bulk one. Keys and nonces are [`crate::aead_media`]'s; the header is the
//! associated data. HKDF-Expand with SHA-256, integers in `info` big-endian:
//!
//! | From | `info` | Gives |
//! |---|---|---|
//! | exported | `rl media h2c`, `rl media c2h` | the direction's secret |
//! | exported | `rl bulk` | [`bulk_binding`], 32 bytes |
//! | direction | `rl key` + period u64 | key, 16 or 32 bytes |
//! | direction | `rl iv` + period u64 | nonce base, 12 bytes; XOR the sequence into its last 8 |
//! | direction | `rl id` + counter u64 | connection id, 6 bytes |
//!
//! [`Sealer`] is the only source of its direction's numbers: [`Sealer::claim`] gives a run of them
//! away, and a [`Batch`] uses each once. So threads may seal at the same time, and no number is
//! sealed twice. Before the last number, and after [`Sealer::stop`], there is none.
//!
//! [`Opener`] asks what costs least first: a known id, a number it hasn't seen, and not one too far
//! ahead. Then it opens, and only what opened moves the window, the keys or the ids.

use crate::aead_media::{
    MEDIA_KEY_PACKETS, MediaKeys, MediaSuite, PacketKey, SlidingReplayWindow, StreamRole, TAG_LEN,
    media_nonce,
};
use crate::spake2::hkdf_expand_sha256;
use rubylight_protocol::native::datagram::{
    CONNECTION_ID_BYTES, HEADER_BYTES, Header, MAX_DATAGRAM, MIN_DATAGRAM,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroizing;

pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-Rubylight-Media-v1";

/// Ids after the current one that a receiver takes. A change of address uses the next.
pub const IDS_AHEAD: usize = 8;

/// Numbers end before this one.
const END: u64 = u64::MAX;

pub type ConnectionId = [u8; CONNECTION_ID_BYTES];

/// The exporter's context: the protocol name with its length as u16, little-endian, SHA-256 of
/// the client's and of the host's certificate, and the nonce from the host's hello. The exporter
/// alone doesn't cover the client's certificate.
pub fn exporter_context(
    alpn: &[u8],
    client: &[u8; 32],
    host: &[u8; 32],
    nonce: &[u8; 16],
) -> Vec<u8> {
    let mut context = crate::spake2::exporter_context(alpn, client, host);
    context.extend_from_slice(nonce);
    context
}

/// What the bulk connection's hello names its first connection with.
pub fn bulk_binding(exported: &[u8; 32]) -> [u8; 32] {
    let mut out = [0; 32];
    hkdf_expand_sha256(exported, &[b"rl bulk"], &mut out);
    out
}

/// One direction of a connection.
struct Direction {
    suite: MediaSuite,
    secret: Zeroizing<[u8; 32]>,
}

impl Direction {
    fn key(&self, period: u64) -> PacketKey {
        PacketKey::derive(self.suite, &self.secret, period)
    }

    fn id(&self, counter: u64) -> ConnectionId {
        let mut id = [0; CONNECTION_ID_BYTES];
        hkdf_expand_sha256(&self.secret, &[b"rl id", &counter.to_be_bytes()], &mut id);
        id
    }
}

/// Both ends of a connection's datagrams for `role`.
pub fn connection(exported: &[u8; 32], suite: MediaSuite, role: StreamRole) -> (Sealer, Opener) {
    let keys = MediaKeys::derive(exported, suite);
    let direction = |secret: &[u8; 32]| Direction {
        suite,
        secret: Zeroizing::new(*secret),
    };
    let (host, client) = (
        direction(&keys.host_to_client),
        direction(&keys.client_to_host),
    );
    match role {
        StreamRole::Host => (Sealer::new(host), Opener::new(client)),
        StreamRole::Client => (Sealer::new(client), Opener::new(host)),
    }
}

/// Why there is no number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealError {
    /// The connection ended, or its numbers did.
    Stopped,
    /// The batch has used all of its numbers.
    Used,
    /// The packet is shorter than [`MIN_DATAGRAM`] or longer than [`MAX_DATAGRAM`].
    Size,
}

/// Gives out a direction's numbers and seals with them.
pub struct Sealer {
    direction: Direction,
    state: Mutex<Sealing>,
}

struct Sealing {
    next: u64,
    period: u64,
    key: Arc<PacketKey>,
    counter: u64,
    id: ConnectionId,
}

impl Sealer {
    fn new(direction: Direction) -> Self {
        let state = Mutex::new(Sealing {
            next: 0,
            period: 0,
            key: Arc::new(direction.key(0)),
            counter: 0,
            id: direction.id(0),
        });
        Self { direction, state }
    }

    fn state(&self) -> MutexGuard<'_, Sealing> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The next `count` numbers, for that many packets right before they leave: one that isn't
    /// sent looks lost to the other side.
    pub fn claim(&self, count: u16) -> Result<Batch, SealError> {
        let mut state = self.state();
        let first = state.next;
        let end = first
            .checked_add(u64::from(count))
            .filter(|_| first < END)
            .ok_or(SealError::Stopped)?;
        state.next = end;
        let period = first / MEDIA_KEY_PACKETS;
        if period != state.period {
            state.period = period;
            state.key = Arc::new(self.direction.key(period));
        }
        let key = Arc::clone(&state.key);
        // A batch is far shorter than a period, so it touches two at most.
        let after = if end.saturating_sub(1) / MEDIA_KEY_PACKETS > period {
            state.period = period + 1;
            state.key = Arc::new(self.direction.key(period + 1));
            Arc::clone(&state.key)
        } else {
            Arc::clone(&key)
        };
        Ok(Batch {
            id: state.id,
            next: first,
            end,
            period,
            keys: [key, after],
        })
    }

    /// Claims a number and seals one packet with it; see [`Batch::seal`].
    pub fn seal(&self, packet: &mut [u8]) -> Result<u64, SealError> {
        check_size(packet)?;
        self.claim(1)?.seal(packet)
    }

    /// Uses the next connection id from now on, for a new address.
    pub fn next_connection(&self) {
        let mut state = self.state();
        state.counter += 1;
        state.id = self.direction.id(state.counter);
    }

    /// Gives out no more numbers. Packets of batches that were claimed before may still be sealed.
    pub fn stop(&self) {
        self.state().next = END;
    }
}

/// A run of numbers, each for one packet.
pub struct Batch {
    id: ConnectionId,
    next: u64,
    end: u64,
    period: u64,
    keys: [Arc<PacketKey>; 2],
}

impl Batch {
    /// Numbers left.
    pub fn left(&self) -> usize {
        (self.end - self.next) as usize
    }

    /// Takes the first `count` numbers off into a batch of their own, for another thread. All
    /// that are left when there are fewer.
    pub fn take(&mut self, count: usize) -> Self {
        let first = self.next;
        self.next += count.min(self.left()) as u64;
        Self {
            id: self.id,
            next: first,
            end: self.next,
            period: self.period,
            keys: self.keys.clone(),
        }
    }

    /// Seals a whole datagram in place and returns its number: `packet` is room for the header,
    /// the part, and room for the tag.
    #[inline]
    pub fn seal(&mut self, packet: &mut [u8]) -> Result<u64, SealError> {
        check_size(packet)?;
        if self.next == self.end {
            return Err(SealError::Used);
        }
        let sequence = self.next;
        // Gone even if sealing fails: the cipher may have used it.
        self.next += 1;
        let (header, rest) = packet.split_at_mut(HEADER_BYTES);
        header.copy_from_slice(
            &Header {
                connection: self.id,
                sequence,
            }
            .encode(),
        );
        let key = &self.keys[usize::from(sequence / MEDIA_KEY_PACKETS != self.period)];
        key.seal(sequence, header, rest)
            .map_err(|_| SealError::Size)?;
        Ok(sequence)
    }

    /// [`Self::seal`] for every packet in `packets`: each has `size` bytes, the last may have
    /// fewer. This is a send buffer the system splits by itself.
    pub fn seal_all(&mut self, packets: &mut [u8], size: usize) -> Result<(), SealError> {
        if !(MIN_DATAGRAM..=MAX_DATAGRAM).contains(&size) {
            return Err(SealError::Size);
        }
        packets
            .chunks_mut(size)
            .try_for_each(|packet| self.seal(packet).map(|_| ()))
    }
}

fn check_size(packet: &[u8]) -> Result<(), SealError> {
    if (MIN_DATAGRAM..=MAX_DATAGRAM).contains(&packet.len()) {
        Ok(())
    } else {
        Err(SealError::Size)
    }
}

/// Why a datagram was dropped. Nothing of it was remembered, and nobody gets an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// No datagram of ours, or too short or too long.
    Form,
    /// Another connection's id, or one too far ahead or behind.
    Connection,
    /// Seen already, or older than the window.
    Seen,
    /// More than one key period ahead.
    Ahead,
    /// The tag doesn't match. The part was wiped.
    Forged,
    Stopped,
}

/// A datagram that was opened for the first time.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened<'a> {
    pub sequence: u64,
    /// This is the first with an id newer than all before: its sender changed the address, and
    /// [`Opener::ids`] moved on.
    pub moved: bool,
    pub part: &'a mut [u8],
}

/// Opens a direction's datagrams, each once.
pub struct Opener {
    direction: Direction,
    window: SlidingReplayWindow,
    /// The period of the highest number that was opened, and its key between its neighbours'.
    /// They are derived when the period is proven, so no packet costs a derivation before that.
    period: u64,
    keys: [Option<PacketKey>; 3],
    /// The id before the newest proven one, that one, and [`IDS_AHEAD`] after it.
    ids: VecDeque<ConnectionId>,
    /// The newest proven id's counter.
    counter: u64,
    stopped: bool,
}

impl Opener {
    fn new(direction: Direction) -> Self {
        Self {
            window: SlidingReplayWindow::media(),
            period: 0,
            keys: [None, Some(direction.key(0)), Some(direction.key(1))],
            ids: (0..=IDS_AHEAD as u64).map(|n| direction.id(n)).collect(),
            counter: 0,
            stopped: false,
            direction,
        }
    }

    /// Ids that are this connection's now. If one is another connection's already, close with
    /// [`AGAIN`](rubylight_protocol::native::stream::close::AGAIN).
    pub fn ids(&self) -> impl Iterator<Item = ConnectionId> + '_ {
        self.ids.iter().copied()
    }

    /// Opens a whole datagram in place.
    #[inline]
    pub fn open<'a>(&mut self, packet: &'a mut [u8]) -> Result<Opened<'a>, OpenError> {
        if self.stopped {
            return Err(OpenError::Stopped);
        }
        let header = Header::decode(packet).ok_or(OpenError::Form)?;
        let at = self
            .ids
            .iter()
            .position(|id| *id == header.connection)
            .ok_or(OpenError::Connection)?;
        let sequence = header.sequence;
        if !self.window.would_accept(sequence) {
            return Err(OpenError::Seen);
        }
        if !self.window.plausible(sequence) {
            return Err(OpenError::Ahead);
        }
        let period = sequence / MEDIA_KEY_PACKETS;
        let key = (period + 1)
            .checked_sub(self.period)
            .and_then(|slot| self.keys.get(slot as usize)?.as_ref())
            .ok_or(OpenError::Ahead)?;
        let (clear, rest) = packet.split_at_mut(HEADER_BYTES);
        let (part, tag) = rest
            .split_last_chunk_mut::<TAG_LEN>()
            .ok_or(OpenError::Form)?;
        key.cipher
            .open_in_place(&media_nonce(&key.iv, sequence), clear, tag, part)
            .map_err(|_| OpenError::Forged)?;
        // Proven from here on.
        self.window.accept(sequence);
        if period > self.period {
            self.period = period;
            self.keys.rotate_left(1);
            self.keys[2] = Some(self.direction.key(period + 1));
        }
        Ok(Opened {
            sequence,
            moved: self.advance(at),
            part,
        })
    }

    /// Opens every packet in `packets`, as the system joined them: each has `size` bytes, the last
    /// may have fewer. `each` gets them in order.
    pub fn open_all(
        &mut self,
        packets: &mut [u8],
        size: usize,
        mut each: impl FnMut(Result<Opened<'_>, OpenError>),
    ) {
        if size == 0 {
            return each(Err(OpenError::Form));
        }
        for packet in packets.chunks_mut(size) {
            each(self.open(packet));
        }
    }

    /// Opens nothing more and forgets the ids.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.ids.clear();
        self.keys = [None, None, None];
    }

    /// Takes the id at `at` as the newest when it is newer.
    fn advance(&mut self, at: usize) -> bool {
        // Before the first change there is no id before the current one.
        let current = self.ids.len() - 1 - IDS_AHEAD;
        if at <= current {
            return false;
        }
        for _ in current..at {
            self.counter += 1;
            let ahead = self.direction.id(self.counter + IDS_AHEAD as u64);
            self.ids.push_back(ahead);
        }
        while self.ids.len() > 2 + IDS_AHEAD {
            self.ids.pop_front();
        }
        true
    }
}

#[cfg(test)]
mod tests;
