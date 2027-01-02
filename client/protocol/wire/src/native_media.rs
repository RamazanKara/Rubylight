//! Sealing and opening of the native protocol's datagrams
//! ([`rubylight_protocol::native::datagram`]), for one packet and for a batch.
//!
//! Everything comes from 32 bytes that both ends export from their TLS connection with
//! [`EXPORTER_LABEL`] and [`Handshake::exporter_context`]: a secret per direction, from it a key and
//! nonce base for every [`MEDIA_KEY_PACKETS`] datagrams and the connection ids, and the name of the
//! connection for its bulk one. Keys and nonces are [`crate::aead_media`]'s; the header is the
//! associated data. HKDF-Expand with SHA-256, integers in `info` big-endian:
//!
//! | From | `info` | Gives |
//! |---|---|---|
//! | exported | `rl media h2c` or `rl media c2h` + cipher u8 | the direction's secret |
//! | exported | `rl bulk` | [`bulk_binding`], 32 bytes |
//! | direction | `rl key` + period u64 | key, 16 or 32 bytes |
//! | direction | `rl iv` + period u64 | nonce base, 12 bytes; XOR the sequence into its last 8 |
//! | direction | `rl id` + counter u64 | connection id, 6 bytes |
//! | direction | `rl seq` + counter u64 | that id's offset, 8 bytes, a little-endian u64 |
//!
//! The cipher is the number the host's hello has for it
//! ([`cipher`](rubylight_protocol::native::hello::cipher)).
//!
//! # Changes of address
//!
//! The header carries the sequence plus its id's offset, wrapping. So neither id nor number ties
//! what a device sends from one address to what it sends from the next, once the first is silent.
//! It hides nothing else: on one address the numbers count up by one. While two addresses send at
//! the same time, what goes out on one leaves gaps of the same size in the other's numbers, so who
//! sees both can match them, as by times and sizes, and by the PC's address. Nonce, key period and
//! window use the sequence itself.
//!
//! **No id is ever seen on two addresses.** An id is given out once, whatever became of it, and the
//! numbers come from one counter:
//!
//! - A new address is tried with a [`Candidate`], which has the next fresh id, while media keeps its
//!   own. Once media moves there, [`Sealer::commit`] makes the candidate's id the current one.
//! - [`CANDIDATES`] are open at most (one split-socket pair: pictures and rest, or two
//!   single-socket addresses); one more ends the oldest. When candidates fill up and a current
//!   path has sent packets on its id, that path takes a fresh id so ongoing media advances the
//!   receiver's window; an unanswered hop whose current-path id was never sealed does not burn
//!   another id.
//! - With [`MAX_UNANSWERED_ATTEMPTS`] unanswered attempts at most (matching QUIC's four spare
//!   connection ids), a split-socket sender advances at most [`IDS_AHEAD`] ids beyond the
//!   receiver's newest proven id even while active media keeps sealing to a dead old address, and
//!   a receiver keeps [`IDS_BEHIND`] ids behind the newest proven one so in-flight media on either
//!   old socket is not evicted before the move finishes.
//! - Before answering a check or allocating an id, use [`Opened::may_answer_path`] with the
//!   address history. Reuse an open candidate for retries. A socket moving ahead of the other
//!   can get [`SealError::Ended`] too. Revalidate it with a fresh candidate or move both together.
//!
//! # Ends
//!
//! [`Sealer`] is the only source of its direction's numbers: [`Sealer::claim`] gives a run of them
//! away, and a [`Batch`] uses each once. So threads may seal at the same time, and no number is
//! sealed twice. Before the last number, and after [`Sealer::stop`], there is none.
//!
//! [`Opener`] asks what costs least first: a known id, a number it hasn't seen, and not one too far
//! ahead. Then it opens, and only what opened moves the window, the keys or the ids.
//!
//! Secrets are wiped when an end stops or is dropped. `ring` doesn't wipe its copies of the keys.

use crate::aead_media::{
    MEDIA_KEY_PACKETS, MediaSuite, PacketKey, SlidingReplayWindow, StreamRole, TAG_LEN,
    current_target_prefers_chacha20, media_nonce,
};
use crate::spake2::hkdf_expand_sha256;
use rubylight_protocol::native::datagram::{
    CONNECTION_ID_BYTES, HEADER_BYTES, Header, MAX_DATAGRAM, MIN_DATAGRAM,
};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroize;
pub use zeroize::Zeroizing;

pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-Rubylight-Media-v1";

/// Addresses a side tries at the same time (or one split-socket pair: pictures and rest).
pub const CANDIDATES: usize = 2;

/// Unanswered attempts before falling back to a fresh connection (matches QUIC's four spare CIDs).
pub const MAX_UNANSWERED_ATTEMPTS: usize = 4;

/// Ids after the newest proven one that a receiver takes. Covers the exact split-socket worst case
/// of [`MAX_UNANSWERED_ATTEMPTS`] unanswered attempts (first pair plus three hops of two current
/// and two candidate ids).
pub const IDS_AHEAD: usize = CANDIDATES + (MAX_UNANSWERED_ATTEMPTS - 1) * (2 * CANDIDATES);

/// Ids before the newest proven one that a receiver takes so in-flight old-path media on either
/// socket (including `rest` one below `pictures`) still opens after the worst-case jump.
pub const IDS_BEHIND: usize = IDS_AHEAD + 1;

/// Numbers end before this one.
const END: u64 = u64::MAX;

pub type ConnectionId = [u8; CONNECTION_ID_BYTES];

/// The finished handshake a side is about to export from, and all that has to hold before. The
/// exporter alone covers neither the client's certificate nor whether it is known, and the PC's
/// play port lets devices without one in to pair.
#[derive(Clone, Copy)]
pub struct Handshake<'a> {
    /// The protocol's name that this connection agreed on, 1 to 255 bytes:
    /// [`ALPN`](rubylight_protocol::native::ALPN), or the second desktop's.
    pub alpn: &'a [u8],
    /// The client's own certificate as it was sent in this handshake, DER: on the PC the first that
    /// `peer_certificates` has after the signature was verified. Not a stored one.
    pub client_leaf: &'a [u8],
    /// The PC's, likewise.
    pub host_leaf: &'a [u8],
    /// The session was resumed, so nobody proved a certificate.
    pub resumed: bool,
    /// On the PC: the device with this certificate is paired, and allowed what its hello comes
    /// for. In Nightjar: this is the PC it paired with, and its hello came.
    pub admitted: bool,
    /// What the host's hello says.
    pub suite: MediaSuite,
    pub nonce: &'a [u8; 16],
}

impl Handshake<'_> {
    /// The exporter's context: the protocol's name with its length as u16, little-endian, SHA-256 of
    /// the client's and of the host's certificate, the nonce, and the cipher u8. `None` when this
    /// connection gets no keys.
    pub fn exporter_context(&self) -> Option<Vec<u8>> {
        if !(1..=usize::from(u8::MAX)).contains(&self.alpn.len())
            || self.resumed
            || !self.admitted
            || self.client_leaf.is_empty()
            || self.host_leaf.is_empty()
        {
            return None;
        }
        let hash = |leaf: &[u8]| -> [u8; 32] { Sha256::digest(leaf).into() };
        let (client, host) = (hash(self.client_leaf), hash(self.host_leaf));
        let mut context = crate::spake2::exporter_context(self.alpn, &client, &host);
        context.extend_from_slice(self.nonce);
        context.push(self.suite.cipher_mask_bit());
        Some(context)
    }
}

/// The ciphers this device takes and the one it is fastest with, for its hello: both
/// ([`ciphers`](rubylight_protocol::native::hello::ClientHello::ciphers)), and ChaCha20 first on
/// 32-bit ARM, where it takes 9 µs for a packet and AES 22 even with AES instructions. Elsewhere
/// those decide. [`current_target_prefers_chacha20`] is the one place for that rule.
pub fn ciphers() -> (u8, u8) {
    let fastest = if current_target_prefers_chacha20() {
        MediaSuite::ChaCha20Poly1305
    } else {
        MediaSuite::Aes128Gcm
    };
    let all = [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305];
    let all = all
        .into_iter()
        .fold(0, |all, suite| all | suite.cipher_mask_bit());
    (all, fastest.cipher_mask_bit())
}

/// What the PC answers to them: the client's fastest, or else one of the `ciphers` both allow. `None`
/// when there is none.
pub fn choose(ciphers: u8, fastest: u8) -> Option<MediaSuite> {
    let known = [
        fastest & ciphers,
        ciphers & MediaSuite::Aes128Gcm.cipher_mask_bit(),
        ciphers & MediaSuite::ChaCha20Poly1305.cipher_mask_bit(),
    ];
    known.into_iter().find_map(MediaSuite::from_cipher_mask_bit)
}

/// What the bulk connection's hello names its first connection with.
pub fn bulk_binding(exported: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0; 32]);
    hkdf_expand_sha256(exported, &[b"rl bulk"], &mut *out);
    out
}

/// What the header says for one address: the id, and what is added to the sequence.
#[derive(Clone, Default)]
struct Name {
    id: ConnectionId,
    /// Secret, and wiped with every copy.
    offset: u64,
}

impl Name {
    fn wipe(&mut self) {
        self.id.zeroize();
        self.offset.zeroize();
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        self.wipe();
    }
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

    fn name(&self, counter: u64) -> Name {
        let counter = counter.to_be_bytes();
        let (mut id, mut offset) = ([0; CONNECTION_ID_BYTES], Zeroizing::new([0; 8]));
        hkdf_expand_sha256(&self.secret, &[b"rl id", &counter], &mut id);
        hkdf_expand_sha256(&self.secret, &[b"rl seq", &counter], &mut *offset);
        Name {
            id,
            offset: u64::from_le_bytes(*offset),
        }
    }
}

/// Both ends of a connection's datagrams for `role`: one pair for the whole connection, which all its
/// sockets share. A second one would seal with the same numbers again, so this takes the exported
/// bytes away. Ask for [`bulk_binding`] before.
pub fn connection(
    exported: Zeroizing<[u8; 32]>,
    suite: MediaSuite,
    role: StreamRole,
    destination: SocketAddr,
) -> (Sealer, Opener) {
    let direction = |label: &[u8]| {
        let mut secret = Zeroizing::new([0; 32]);
        hkdf_expand_sha256(
            &exported,
            &[label, &[suite.cipher_mask_bit()]],
            &mut *secret,
        );
        Direction { suite, secret }
    };
    let (host, client) = (direction(b"rl media h2c"), direction(b"rl media c2h"));
    match role {
        StreamRole::Host => (Sealer::new(host, destination), Opener::new(client)),
        StreamRole::Client => (Sealer::new(client, destination), Opener::new(host)),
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
    /// This connection has no such open candidate.
    Ended,
}

/// Gives out a direction's numbers and seals with them.
pub struct Sealer {
    state: Mutex<Sealing>,
}

struct Sealing {
    direction: Direction,
    next: u64,
    period: u64,
    /// None after the end.
    key: Option<Arc<PacketKey>>,
    /// The current id's counter, at most [`CANDIDATES`] below `issued` while active.
    counter: u64,
    name: Name,
    /// Whether `name` sealed a packet since it was assigned; an unanswered hop keeps an unused id.
    rest_used: bool,
    /// The newest id that was given out.
    issued: u64,
    destination: SocketAddr,
    // A validated second socket is a destination, no longer a probe.
    pictures: Option<Pending>,
    pictures_used: bool,
    open: [Option<Pending>; CANDIDATES],
}

/// A local handle only. Two connections can issue the same counter, even at the same time.
/// The allocation's identity stays unique while either the handle or the slot exists.
pub struct Candidate(Arc<()>);

struct Pending {
    handle: Arc<()>,
    counter: u64,
    name: Name,
    destination: SocketAddr,
}

impl Sealer {
    fn new(direction: Direction, destination: SocketAddr) -> Self {
        Self {
            state: Mutex::new(Sealing {
                next: 0,
                period: 0,
                key: Some(Arc::new(direction.key(0))),
                counter: 0,
                name: direction.name(0),
                rest_used: true,
                issued: 0,
                destination,
                pictures: None,
                pictures_used: false,
                open: Default::default(),
                direction,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, Sealing> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The next `count` numbers, for that many packets right before they leave: one that isn't
    /// sent looks lost to the other side. Always send to [`Batch::destination`], sampled
    /// with the id under the same lock as [`Self::commit`].
    pub fn claim(&self, count: u16) -> Result<Batch, SealError> {
        let mut state = self.state();
        let name = state.name.clone();
        let destination = state.destination;
        let batch = state.claim(count, name, destination)?;
        state.rest_used = true;
        Ok(batch)
    }

    /// For one more address to try, or for a socket that moves before the connection's other one.
    /// If [`CANDIDATES`] ids were given out since the current one, that moves on to a fresh one too.
    pub fn candidate(&self, destination: SocketAddr) -> Result<Candidate, SealError> {
        self.issue(destination, 1)
    }

    /// The other socket may arrive later. If an earlier attempt delivered
    /// only one probe, roll the current paths now, never halfway through
    /// issuing the new pair.
    pub fn first_of_pair(&self, destination: SocketAddr) -> Result<Candidate, SealError> {
        self.issue(destination, 2)
    }

    fn issue(&self, destination: SocketAddr, needed: u64) -> Result<Candidate, SealError> {
        let mut state = self.state();
        if state.key.is_none() {
            return Err(SealError::Stopped);
        }
        let free = state.open.iter().filter(|p| p.is_none()).count();
        let current = state
            .pictures
            .as_ref()
            .map_or(state.counter, |p| state.counter.max(p.counter));
        let hop = free < needed as usize
            && state.issued.saturating_sub(current) + needed > CANDIDATES as u64;
        let split = state.pictures.is_some();
        let hop_pictures = hop && split && state.pictures_used;
        let hop_rest = hop && state.rest_used;
        let advance = 1 + u64::from(hop_pictures) + u64::from(hop_rest);
        let counter = state
            .issued
            .checked_add(advance)
            .ok_or(SealError::Stopped)?;
        let mut next_id = state.issued;
        if hop_pictures {
            next_id += 1;
            let name = state.direction.name(next_id);
            let pictures = state.pictures.as_mut().unwrap();
            pictures.counter = next_id;
            pictures.name = name;
            state.pictures_used = false;
        }
        if hop_rest {
            next_id += 1;
            state.counter = next_id;
            state.name = state.direction.name(next_id);
            state.rest_used = false;
        }
        debug_assert_eq!(next_id + 1, counter);
        state.issued = counter;
        for slot in &mut state.open {
            if slot
                .as_ref()
                .is_some_and(|p| counter.saturating_sub(p.counter) > CANDIDATES as u64)
            {
                *slot = None;
            }
        }
        while state.open.iter().filter(|p| p.is_none()).count() < needed as usize {
            let Some(oldest) = state
                .open
                .iter()
                .enumerate()
                .filter_map(|(i, slot)| slot.as_ref().map(|p| (i, p.counter)))
                .min_by_key(|&(_, c)| c)
                .map(|(i, _)| i)
            else {
                break;
            };
            state.open[oldest] = None;
        }
        let handle = Arc::new(());
        let name = state.direction.name(counter);
        let slot = state
            .open
            .iter_mut()
            .find(|p| p.is_none())
            .expect("open candidate slot");
        *slot = Some(Pending {
            handle: Arc::clone(&handle),
            counter,
            name,
            destination,
        });
        Ok(Candidate(handle))
    }

    /// [`Self::claim`] for what goes to that address.
    pub fn claim_for(&self, candidate: &Candidate, count: u16) -> Result<Batch, SealError> {
        let mut state = self.state();
        let (is_pictures, name, destination) = match state.pictures.as_ref() {
            Some(p) if Arc::ptr_eq(&p.handle, &candidate.0) => {
                (true, p.name.clone(), p.destination)
            }
            _ => {
                let pending = state.open(candidate)?;
                (false, pending.name.clone(), pending.destination)
            }
        };
        let batch = state.claim(count, name, destination)?;
        if is_pictures {
            state.pictures_used = true;
        }
        Ok(batch)
    }

    /// Keep a proven picture destination available to claim_for while the
    /// next two addresses are under test. Replace it only after confirmation.
    pub fn commit_pictures(&self, candidate: &Candidate) -> Result<(), SealError> {
        let mut state = self.state();
        state.pin(candidate)
    }

    /// The two proofs belong together. A superseded picture candidate
    /// must never switch Rest on its own.
    pub fn commit_pair(
        &self,
        rest: Candidate,
        pictures: Option<&Candidate>,
    ) -> Result<(), SealError> {
        let mut state = self.state();
        let pending = state.open(&rest)?;
        let (counter, name, destination) =
            (pending.counter, pending.name.clone(), pending.destination);
        if let Some(pictures) = pictures {
            if Arc::ptr_eq(&pictures.0, &rest.0) {
                return Err(SealError::Ended);
            }
            state.pin(pictures)?;
        }
        state.close(&rest);
        state.counter = counter;
        state.name = name;
        state.rest_used = true;
        state.destination = destination;
        Ok(())
    }

    /// Seals one packet and returns its number and destination together.
    pub fn seal(&self, packet: &mut [u8]) -> Result<(u64, SocketAddr), SealError> {
        check_size(packet)?;
        let mut batch = self.claim(1)?;
        Ok((batch.seal(packet)?, batch.destination()))
    }

    /// Switches the current id and address together. Batches already claimed keep both.
    pub fn commit(&self, candidate: Candidate) -> Result<(), SealError> {
        self.commit_pair(candidate, None)
    }

    /// Gives out no more numbers and wipes the secret. Packets of batches that were claimed before
    /// may still be sealed; the last of them drops the key.
    pub fn stop(&self) {
        let mut state = self.state();
        state.next = END;
        state.direction.secret.zeroize();
        state.key = None;
        state.name = Name::default();
        state.rest_used = false;
        state.open = Default::default();
        state.pictures = None;
        state.pictures_used = false;
    }
}

impl Sealing {
    fn pin(&mut self, candidate: &Candidate) -> Result<(), SealError> {
        self.open(candidate)?;
        let slot = self
            .open
            .iter_mut()
            .find(|p| {
                p.as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.handle, &candidate.0))
            })
            .ok_or(SealError::Ended)?;
        self.pictures = slot.take();
        self.pictures_used = true;
        Ok(())
    }

    fn open(&self, candidate: &Candidate) -> Result<&Pending, SealError> {
        if self.key.is_none() {
            return Err(SealError::Stopped);
        }
        self.open
            .iter()
            .flatten()
            .find(|p| Arc::ptr_eq(&p.handle, &candidate.0))
            .ok_or(SealError::Ended)
    }

    fn close(&mut self, candidate: &Candidate) {
        for slot in &mut self.open {
            if slot
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.handle, &candidate.0))
            {
                *slot = None;
            }
        }
    }

    fn claim(
        &mut self,
        count: u16,
        name: Name,
        destination: SocketAddr,
    ) -> Result<Batch, SealError> {
        let first = self.next;
        let end = first
            .checked_add(u64::from(count))
            .filter(|_| first < END)
            .ok_or(SealError::Stopped)?;
        let period = first / MEDIA_KEY_PACKETS;
        let key = match &self.key {
            None => return Err(SealError::Stopped),
            Some(key) if period == self.period => Arc::clone(key),
            Some(_) => self.turn(period),
        };
        // A batch is far shorter than a period, so it touches two at most.
        let after = if end.saturating_sub(1) / MEDIA_KEY_PACKETS > period {
            self.turn(period + 1)
        } else {
            Arc::clone(&key)
        };
        self.next = end;
        Ok(Batch {
            name,
            destination,
            next: first,
            end,
            period,
            keys: [key, after],
        })
    }

    /// Takes the key of `period` as the newest.
    fn turn(&mut self, period: u64) -> Arc<PacketKey> {
        let key = Arc::new(self.direction.key(period));
        self.period = period;
        self.key = Some(Arc::clone(&key));
        key
    }
}

/// A run of numbers, each for one packet.
pub struct Batch {
    destination: SocketAddr,
    name: Name,
    next: u64,
    end: u64,
    period: u64,
    keys: [Arc<PacketKey>; 2],
}

impl Batch {
    /// Send only to this address, even after a concurrent move.
    pub fn destination(&self) -> SocketAddr {
        self.destination
    }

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
            name: self.name.clone(),
            destination: self.destination,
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
                connection: self.name.id,
                sequence: sequence.wrapping_add(self.name.offset),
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
    /// This is the first with an id newer than all before: its sender uses or tries another
    /// address, or others failed. [`Opener::ids`] moved on. Look at all of them again.
    pub moved: bool,
    /// Number of ids behind the newest proven one when this packet opened.
    pub behind: usize,
    /// The authenticated position in this direction's connection id sequence.
    pub counter: u64,
    pub part: &'a mut [u8],
}

impl Opened<'_> {
    /// Check at opening, before answering a path check or issuing an id. The socket owner
    /// remembers ended addresses. Late media has a wider window and still counts.
    pub fn may_answer_path(&self, address_ended: bool) -> bool {
        !address_ended && self.behind <= CANDIDATES
    }
}

/// Opens a direction's datagrams, each once.
pub struct Opener {
    direction: Direction,
    window: SlidingReplayWindow,
    /// The period of the highest number that was opened, and its key between its neighbours'.
    /// They are derived when the period is proven, so no packet costs a derivation before that.
    period: u64,
    keys: [Option<PacketKey>; 3],
    /// Up to [`IDS_BEHIND`] before the newest proven id, that one, and [`IDS_AHEAD`] after it.
    names: VecDeque<Name>,
    /// The newest proven id's counter.
    counter: u64,
    stopped: bool,
}

impl Opener {
    fn new(direction: Direction) -> Self {
        // All it ever holds, so that no copy is left behind where it was before.
        let mut names = VecDeque::with_capacity(IDS_BEHIND + 1 + IDS_AHEAD);
        names.extend((0..=IDS_AHEAD as u64).map(|n| direction.name(n)));
        Self {
            window: SlidingReplayWindow::media(),
            period: 0,
            keys: [None, Some(direction.key(0)), Some(direction.key(1))],
            names,
            counter: 0,
            stopped: false,
            direction,
        }
    }

    /// Ids that are this connection's now: for whoever finds the connection by them, at the start
    /// and after every [`Opened::moved`]. If one is another connection's already, or is here
    /// twice, close with [`AGAIN`](rubylight_protocol::native::stream::close::AGAIN). That holds
    /// for each side.
    pub fn ids(&self) -> impl Iterator<Item = ConnectionId> + '_ {
        self.names.iter().map(|name| name.id)
    }

    /// Opens a whole datagram in place.
    #[inline]
    pub fn open<'a>(&mut self, packet: &'a mut [u8]) -> Result<Opened<'a>, OpenError> {
        if self.stopped {
            return Err(OpenError::Stopped);
        }
        let header = Header::decode(packet).ok_or(OpenError::Form)?;
        // The newest of two that are the same: the other would never let the ids move on.
        let at = self
            .names
            .iter()
            .rposition(|name| name.id == header.connection)
            .ok_or(OpenError::Connection)?;
        let sequence = header.sequence.wrapping_sub(self.names[at].offset);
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
        if !key
            .cipher
            .opens(&media_nonce(&key.iv, sequence), clear, tag, part)
        {
            return Err(OpenError::Forged);
        }
        // Proven from here on.
        self.window.accept(sequence);
        if period > self.period {
            self.period = period;
            self.keys.rotate_left(1);
            self.keys[2] = Some(self.direction.key(period + 1));
        }
        Ok(Opened {
            sequence,
            behind: (self.names.len() - 1 - IDS_AHEAD).saturating_sub(at),
            counter: self.counter + at as u64 + IDS_AHEAD as u64 + 1 - self.names.len() as u64,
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

    /// Opens nothing more, forgets the ids and wipes the secret.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.names.clear();
        self.direction.secret.zeroize();
        self.keys = [None, None, None];
    }

    /// Takes the id at `at` as the newest when it is newer.
    fn advance(&mut self, at: usize) -> bool {
        // Before the first change there is no id before the current one.
        let current = self.names.len() - 1 - IDS_AHEAD;
        if at <= current {
            return false;
        }
        for _ in current..at {
            if self.names.len() == IDS_BEHIND + 1 + IDS_AHEAD {
                // Here, because taking it out leaves its bytes in the queue's memory.
                self.names[0].wipe();
                self.names.pop_front();
            }
            self.counter += 1;
            let ahead = self.direction.name(self.counter + IDS_AHEAD as u64);
            self.names.push_back(ahead);
        }
        true
    }
}

#[cfg(test)]
mod tests;
