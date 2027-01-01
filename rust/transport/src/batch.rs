//! UDP segmentation offload (`segmented send`) batches, runs, and ancillary control buffers.
use super::{
    datagram::{
        SegmentedFailure, UNSEGMENTED, WaitBudget, WritableWaits, buffer_available,
        classify_segmented_error, route_unavailable, send_one, send_with_retry, transient,
    },
    reply::ReplySocket,
};
use crate::error::*;
use crate::platform::{Ancillary, send_message};
use anyhow::Result;
use arrayvec::ArrayVec;
use butterpollo_media_policy::network_pacing::FrameRetryBudget;
use std::io::IoSlice;
use std::net::{IpAddr, SocketAddr, UdpSocket};

/// Cumulative drop counters read from [`Batch::drops`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchDrops {
    pub dropped: u64,
    pub oversized: u64,
    pub route_unavailable: u64,
}

/// Per-batch or per-frame datagram drop breakdown computed by [`Batch::drops_since`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchDropDelta {
    pub dropped: u64,
    pub oversized: u64,
    pub route_unavailable: u64,
    pub refused: u64,
}

impl BatchDropDelta {
    pub fn any(&self) -> bool {
        self.dropped > 0
    }

    pub fn route_only(&self) -> bool {
        self.route_unavailable > 0 && self.refused == 0 && self.oversized == 0
    }
}

/// How long a peer whose link refused a segmented send gets single datagrams. The next try
/// notices a new route; one that is refused again loses nothing but its system call.
pub const UNSEGMENTED_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Per-message segmentation leaves the shared socket's options untouched.
pub struct Batch {
    /// Optional per-stream count of eligible batches retried or sent without segmentation.
    pub gso_fallback_batches: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    pub(super) offload: bool,
    /// The peer whose link refused a segmented send, and when.
    pub(super) unsegmented: Option<(SocketAddr, std::time::Instant)>,
    pub(super) warned_offload: bool,
    pub system_calls: u64,
    /// Datagrams lost to transient send errors (full buffer, route unavailable, oversized).
    pub dropped: u64,
    /// Packets handed to the kernel in the last [`Batch::send`] call.
    pub(super) last_sent: usize,
    /// Bitmask of packet indices (`0..64`) handed to the kernel in the last [`Batch::send`] call.
    pub(super) last_sent_mask: u64,
    /// Datagrams the path refused because they are larger than its MTU with
    /// `IP_DONTFRAGMENT`/`IPV6_DONTFRAG` set; also counted in `dropped`.
    pub oversized: u64,
    /// Datagrams dropped because the PC had no route to the peer; also counted in `dropped`.
    pub route_unavailable: u64,
    /// The sender's socket refuses fragmentation ([`super::set_dont_fragment`]), as
    /// the PyroWave probe's does for a jumbo path, so an oversized datagram is
    /// a lost packet to report, not a send error that ends the stream.
    pub dont_fragment: bool,
    /// Enabled by the sender only for pacing traces.
    pub waits: Option<WritableWaits>,
    /// Socket wait shared by all sends of this frame, including successful retries.
    pub(super) frame: Option<FrameRetryBudget>,
    pub(super) unreported: u64,
    pub(super) reported: Option<std::time::Instant>,
    pub(super) unreported_route: u64,
    pub(super) reported_route: Option<std::time::Instant>,
    /// The control data and address of the last segmented send, rebuilt only
    /// when the peer, the first packet's size or the source changes.
    pub(super) segmented: Option<Segmented>,
    /// Reusable high-resolution backoff timer moved into each batch's
    /// [`WaitBudget`] instead of creating and closing a kernel timer per batch.
    pub(super) backoff_timer: Option<crate::Timer>,
}
impl Default for Batch {
    fn default() -> Self {
        Self {
            offload: !cfg!(target_os = "macos"),
            gso_fallback_batches: None,
            unsegmented: None,
            warned_offload: false,
            system_calls: 0,
            dropped: 0,
            last_sent: 0,
            last_sent_mask: 0,
            oversized: 0,
            route_unavailable: 0,
            dont_fragment: false,
            waits: None,
            frame: None,
            unreported: 0,
            reported: None,
            unreported_route: 0,
            reported_route: None,
            segmented: None,
            backoff_timer: None,
        }
    }
}

pub(super) fn segmented_retries_in_place(error: Code) -> bool {
    error != NO_BUFFER
}

impl Batch {
    pub(super) fn disable_offload(&mut self, error: Code) {
        self.offload = false;
        // Warn only once for this sender.
        if !std::mem::replace(&mut self.warned_offload, true) {
            tracing::warn!(
                code = error.0,
                "UDP segmentation unavailable or this batch could not be segmented; using individual datagrams with more CPU overhead. Update the network driver or lower bitrate if sending stalls"
            );
        }
    }

    /// All batches of one video frame share a cumulative wait for socket space.
    pub fn begin_frame(&mut self, wait: std::time::Duration) {
        self.begin_frame_with_enobufs(wait, wait);
    }

    /// During startup only driver pressure may use the wider ENOBUFS window.
    pub fn begin_frame_with_enobufs(
        &mut self,
        wait: std::time::Duration,
        enobufs_wait: std::time::Duration,
    ) {
        self.offload = !cfg!(target_os = "macos");
        self.frame = Some(FrameRetryBudget::new(wait, enobufs_wait));
    }

    /// Whether batches to `peer` go out as segmented sends.
    pub(super) fn segments(&self, peer: SocketAddr) -> bool {
        self.offload
            && self
                .unsegmented
                .is_none_or(|(refused, at)| refused != peer || at.elapsed() >= UNSEGMENTED_FOR)
    }

    /// The link to `peer` refused a segmented send. Said once: it stays so for most streams.
    pub(super) fn segmentation_refused(&mut self, _peer: SocketAddr, error: Code) {
        #[cfg(target_os = "linux")]
        if error == NO_OFFLOAD {
            self.unsegmented = Some((_peer, std::time::Instant::now()));
        }
        self.disable_offload(error);
    }

    /// The frame is over: a later batch outside a frame gets its own wait.
    pub fn end_frame(&mut self) {
        self.frame = None;
    }

    pub fn frame_wait_spent(&self) -> bool {
        self.frame.as_ref().is_some_and(FrameRetryBudget::spent)
    }

    /// Both packet layouts carry the same accumulated socket wait and timer
    /// into the next batch, even when the last retry succeeded.
    fn with_budget(
        &mut self,
        send: impl FnOnce(&mut Self, &mut WaitBudget) -> Result<usize>,
    ) -> Result<usize> {
        let mut budget = WaitBudget {
            frame: self.frame.take(),
            owned_timer: self.backoff_timer.take(),
            ..Default::default()
        };
        let result = send(self, &mut budget);
        self.frame = budget.frame.take();
        self.backoff_timer = budget.owned_timer.take();
        result
    }

    /// How many of the leading `packets` one segmented send carries: equal
    /// sizes, then at most one shorter, at most 64 and 65507 bytes in all.
    /// The shorter tail rides along, as it would otherwise take a paced
    /// iteration and a syscall of its own. An empty datagram is never in a
    /// batch: segmentation would not send it.
    pub fn count(packets: &[Vec<u8>], limit: usize) -> usize {
        let Some(first) = packets.first() else {
            return 0;
        };
        let size = first.len();
        if size == 0 {
            return 1;
        }
        let limit = limit.min(65507);
        let max = (limit / size).clamp(1, 64);
        let (mut count, mut total) = (0, 0);
        for packet in packets.iter().take(max) {
            if packet.len() != size {
                break;
            }
            count += 1;
            total += size;
        }
        if let Some(tail) = packets.get(count) {
            let len = tail.len();
            if count < 64 && len > 0 && len < size && total + len <= limit {
                count += 1;
            }
        }
        count.max(1)
    }
    /// How many leading equal-sized (`stride`) datagrams in a contiguous slab one
    /// segmented UDP GSO send carries: at most 64 packets and `limit.min(65507)` bytes.
    pub fn slab_count(remaining_packets: usize, stride: usize, limit: usize) -> usize {
        if remaining_packets == 0 {
            return 0;
        }
        if stride == 0 {
            return 1;
        }
        let limit = limit.min(65507);
        (limit / stride).clamp(1, 64).min(remaining_packets)
    }

    /// Submit `count` contiguous packets in one buffer for UDP segmentation.
    /// On Windows this also avoids up to 64 separate buffer probes in `afd.sys`.
    pub fn send_slab(
        &mut self,
        socket: &ReplySocket,
        slab: &[u8],
        stride: usize,
        count: usize,
        peer: SocketAddr,
    ) -> Result<usize> {
        self.last_sent = 0;
        self.last_sent_mask = 0;
        if count == 0 || stride == 0 {
            return Ok(0);
        }
        debug_assert_eq!(slab.len(), count * stride);
        let mut source = socket.source(peer);
        self.with_budget(|batch, budget| {
            batch.send_slab_within(socket, slab, stride, count, peer, &mut source, budget)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn send_slab_within(
        &mut self,
        socket: &ReplySocket,
        slab: &[u8],
        stride: usize,
        count: usize,
        peer: SocketAddr,
        source: &mut Option<IpAddr>,
        budget: &mut WaitBudget,
    ) -> Result<usize> {
        let eligible = count > 1 && count <= 64 && slab.len() <= 65507;
        if eligible && self.segments(peer) {
            let result;
            (result, *source) = socket.send_pinned(peer, *source, |source| {
                self.send_segmented_contiguous(socket, slab, stride, peer, source, budget)
            })?;
            match result {
                Ok(sent) => {
                    self.last_sent = count;
                    self.last_sent_mask = if count >= 64 {
                        u64::MAX
                    } else {
                        (1u64 << count) - 1
                    };
                    return Ok(sent);
                }
                Err(error) => match classify_segmented_error(error) {
                    SegmentedFailure::DisableOffload => {
                        self.segmentation_refused(peer, error);
                    }
                    SegmentedFailure::FallbackDatagrams => {}
                    SegmentedFailure::DropBatch => {
                        self.dropped(count, error);
                        return Ok(0);
                    }
                    SegmentedFailure::Fatal => {
                        return Err(std::io::Error::from_raw_os_error(error.0).into());
                    }
                },
            }
        }
        self.count_fallback(eligible);
        self.send_datagrams(
            socket,
            slab.chunks_exact(stride).take(count),
            peer,
            source,
            budget,
        )
    }

    /// One send with UDP segmentation over contiguous `slab` bytes.
    fn send_segmented_contiguous(
        &mut self,
        socket: &UdpSocket,
        slab: &[u8],
        stride: usize,
        peer: SocketAddr,
        source: Option<IpAddr>,
        budget: &mut WaitBudget,
    ) -> Result<std::result::Result<usize, Code>> {
        let size = u32::try_from(stride)?;
        let segmented = Segmented::prepare(&mut self.segmented, peer, size, source);
        let expected = slab.len();
        let buffer = [IoSlice::new(slab)];
        let system_calls = &mut self.system_calls;
        let result = send_with_retry(
            || {
                *system_calls += 1;
                send_message(socket, &buffer, &segmented.address, &segmented.control)
            },
            |error| {
                segmented_retries_in_place(error)
                    && buffer_available(socket, error, budget, self.waits.as_mut())
            },
        );
        Ok(match result {
            Ok(sent) => {
                anyhow::ensure!(sent == expected, "incomplete UDP batch");
                Ok(sent)
            }
            Err(error) => Err(error),
        })
    }

    /// Snapshot cumulative drop counters so callers can separate socket congestion from
    /// route unavailability or MTU refusals.
    pub fn drops(&self) -> BatchDrops {
        BatchDrops {
            dropped: self.dropped,
            oversized: self.oversized,
            route_unavailable: self.route_unavailable,
        }
    }
    /// Compute drops recorded since `before`.
    pub fn drops_since(&self, before: BatchDrops) -> BatchDropDelta {
        let dropped = self.dropped.saturating_sub(before.dropped);
        let oversized = self.oversized.saturating_sub(before.oversized);
        let route_unavailable = self
            .route_unavailable
            .saturating_sub(before.route_unavailable);
        let refused = dropped
            .saturating_sub(oversized)
            .saturating_sub(route_unavailable);
        BatchDropDelta {
            dropped,
            oversized,
            route_unavailable,
            refused,
        }
    }
    /// Count dropped datagrams and report them at most every 5 seconds.
    pub(super) fn dropped(&mut self, count: usize, error: Code) {
        if let Some(trace) = self.waits.as_mut() {
            trace.last_error = error.0;
        }
        self.dropped += count as u64;
        if route_unavailable(error) {
            self.route_unavailable += count as u64;
            self.unreported_route += count as u64;
            if self
                .reported_route
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5))
            {
                tracing::warn!(
                    code = error.0,
                    dropped = self.unreported_route,
                    "UDP send failed: the network route to the client is unavailable, so packets were dropped until the connection returns"
                );
                self.unreported_route = 0;
                self.reported_route = Some(std::time::Instant::now());
            }
            return;
        }
        self.unreported += count as u64;
        if self
            .reported
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5))
        {
            tracing::warn!(
                code = error.0,
                dropped = self.unreported,
                "UDP send failed: the socket stayed full, so packets were dropped and the client may stutter. The PC could not send fast enough (its CPU or network adapter fell behind); close other work on the PC or lower the bitrate"
            );
            self.unreported = 0;
            self.reported = Some(std::time::Instant::now());
        }
    }
    /// Count datagrams as refused by a full socket without sending them,
    /// for `BUTTERPOLLO_TEST_SEND_OUTAGE`.
    pub fn refuse(&mut self, count: usize) {
        self.last_sent = 0;
        self.last_sent_mask = 0;
        self.dropped(count, WOULD_BLOCK);
    }
    /// Number of packets sent in the last [`Batch::send`] call.
    pub fn sent_packets(&self) -> usize {
        self.last_sent
    }
    /// Bitmask of packet indices (`0..64`) sent in the last [`Batch::send`] call.
    pub fn last_sent_mask(&self) -> u64 {
        self.last_sent_mask
    }
    /// Count datagrams the path refused for their size with fragmentation
    /// refused: lost like a full buffer's, and reported once every 5 seconds as
    /// the jumbo path's fault rather than a transient socket error.
    pub(super) fn too_large(&mut self, count: usize, error: Code) {
        if let Some(trace) = self.waits.as_mut() {
            trace.last_error = error.0;
        }
        self.dropped += count as u64;
        self.oversized += count as u64;
        if self
            .reported
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5))
        {
            tracing::warn!(
                code = error.0,
                dropped = count,
                "video datagrams exceed the path MTU and are dropped: the offered packet size plus 64 bytes of RTP, UDP and IPv6 headers must fit every hop's MTU"
            );
            self.reported = Some(std::time::Instant::now());
        }
    }
    /// Bytes handed to the kernel. Datagrams that hit a transient error are
    /// dropped, as Vibepollo does, rather than ending the stream. The batch
    /// shares one writable wait: under congestion it drops rather than
    /// holding the frame for a wait per datagram. They leave from the
    /// address `peer` reached.
    pub fn send(
        &mut self,
        socket: &ReplySocket,
        packets: &[Vec<u8>],
        peer: SocketAddr,
    ) -> Result<usize> {
        self.last_sent = 0;
        self.last_sent_mask = 0;
        if packets.is_empty() {
            return Ok(0);
        }
        let mut source = socket.source(peer);
        self.with_budget(|batch, budget| {
            batch.send_within(socket, packets, peer, &mut source, budget)
        })
    }
    fn send_within(
        &mut self,
        socket: &ReplySocket,
        packets: &[Vec<u8>],
        peer: SocketAddr,
        source: &mut Option<IpAddr>,
        budget: &mut WaitBudget,
    ) -> Result<usize> {
        let eligible = packets.len() > 1
            && packets.len() <= 64
            && !packets[0].is_empty()
            && packets[..packets.len() - 1]
                .iter()
                .all(|p| p.len() == packets[0].len())
            && (1..=packets[0].len()).contains(&packets.last().unwrap().len());
        if eligible && self.segments(peer) {
            let result;
            (result, *source) = socket.send_pinned(peer, *source, |source| {
                self.send_segmented(socket, packets, peer, source, budget)
            })?;
            match result {
                Ok(sent) => {
                    self.last_sent = packets.len();
                    self.last_sent_mask = if packets.len() >= 64 {
                        u64::MAX
                    } else {
                        (1u64 << packets.len()) - 1
                    };
                    return Ok(sent);
                }
                Err(error) => match classify_segmented_error(error) {
                    // TOO_LARGE here can be the offload's own limit, not the
                    // path's MTU: stop segmenting for a while and send the datagrams one
                    // by one, where an oversized one is counted as such. Dropping
                    // the batch would leave every later batch dropped as well.
                    SegmentedFailure::DisableOffload => {
                        self.segmentation_refused(peer, error);
                    }
                    // Transient ENOBUFS on a multi-packet GSO buffer can still
                    // leave room for individual datagrams; keep offload enabled
                    // for later batches once driver pressure clears.
                    SegmentedFailure::FallbackDatagrams => {}
                    SegmentedFailure::DropBatch => {
                        self.dropped(packets.len(), error);
                        return Ok(0);
                    }
                    SegmentedFailure::Fatal => {
                        return Err(std::io::Error::from_raw_os_error(error.0).into());
                    }
                },
            }
        }
        self.count_fallback(eligible);
        self.send_datagrams(
            socket,
            packets.iter().map(Vec::as_slice),
            peer,
            source,
            budget,
        )
    }

    fn count_fallback(&self, eligible: bool) {
        if eligible && let Some(counter) = &self.gso_fallback_batches {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The GSO fallback preserves the same pacing boundary, source address
    /// and frame retry budget, even if a partial prefix already went out.
    fn send_datagrams<'a>(
        &mut self,
        socket: &ReplySocket,
        packets: impl ExactSizeIterator<Item = &'a [u8]> + Clone,
        peer: SocketAddr,
        source: &mut Option<IpAddr>,
        budget: &mut WaitBudget,
    ) -> Result<usize> {
        let count = packets.len();
        #[cfg(target_os = "linux")]
        let accepted = if count > 1 {
            self.system_calls += 1;
            crate::platform::send_many(socket, peer, *source, packets.clone())
        } else {
            0
        };
        #[cfg(any(windows, target_os = "macos"))]
        let accepted = 0;
        let mut sent = 0;
        for (index, packet) in packets.enumerate() {
            if index >= accepted {
                let result;
                (result, *source) = socket.send_pinned(peer, *source, |source| {
                    self.system_calls += 1;
                    send_one(socket, packet, peer, source, budget, self.waits.as_mut())
                })?;
                match result {
                    Ok(()) => {}
                    // A datagram over the path MTU loses only its own slot.
                    Err(error) if error == TOO_LARGE => {
                        self.too_large(1, error);
                        continue;
                    }
                    Err(error) if transient(error) => {
                        self.dropped(count - index, error);
                        break;
                    }
                    Err(error) => return Err(std::io::Error::from_raw_os_error(error.0).into()),
                }
            }
            sent += packet.len();
            self.last_sent += 1;
            if index < 64 {
                self.last_sent_mask |= 1u64 << index;
            }
        }
        Ok(sent)
    }

    /// One segmented send with UDP segmentation from `source`, retried once when
    /// the socket buffer is full and frees up within `budget`. The inner error
    /// is the native socket error.
    pub(super) fn send_segmented(
        &mut self,
        socket: &UdpSocket,
        packets: &[Vec<u8>],
        peer: SocketAddr,
        source: Option<IpAddr>,
        budget: &mut WaitBudget,
    ) -> Result<std::result::Result<usize, Code>> {
        let size = u32::try_from(packets[0].len())?;
        // Rebuild the address and control data only when they changed, then
        // fill the stack buffers and count their bytes in one pass.
        let segmented = Segmented::prepare(&mut self.segmented, peer, size, source);
        let mut expected = 0;
        let mut buffers = ArrayVec::<_, 64>::new();
        for packet in packets {
            expected += packet.len();
            buffers.push(IoSlice::new(packet));
        }
        let system_calls = &mut self.system_calls;
        let result = send_with_retry(
            || {
                *system_calls += 1;
                send_message(socket, &buffers, &segmented.address, &segmented.control)
            },
            // Transient ENOBUFS on a multi-packet GSO buffer falls back immediately
            // to individual datagrams (which get the full enobufs_deadline) without
            // spending the recovery budget inside send_segmented or disabling offload.
            |error| {
                segmented_retries_in_place(error)
                    && buffer_available(socket, error, budget, self.waits.as_mut())
            },
        );
        Ok(match result {
            Ok(sent) => {
                anyhow::ensure!(sent == expected, "incomplete UDP batch");
                Ok(sent)
            }
            Err(error) => Err(error),
        })
    }
}

/// Datagrams of any size from a plain socket to one peer, in order and in as
/// few system calls as UDP segmentation allows: each run of equal-sized
/// datagrams, the last of a run maybe shorter, goes in one segmented send. For
/// WebRTC, whose RTP packets are equal but for each frame's last and whose
/// other traffic is any size. Linux can submit the same due packets with
/// sendmmsg when the socket does not support segmentation.
pub struct Segments {
    pub(super) offload: bool,
    pub system_calls: u64,
    /// The control data and address of the last segmented run, rebuilt only
    /// when the peer or the first datagram's size changes.
    segmented: Option<Segmented>,
}
impl Default for Segments {
    fn default() -> Self {
        Self {
            offload: !cfg!(target_os = "macos"),
            system_calls: 0,
            segmented: None,
        }
    }
}

/// What became of one [`Segments::send`].
#[derive(Debug, Default)]
pub struct Sent {
    pub datagrams: usize,
    pub bytes: usize,
    /// Datagrams lost to send errors, and the last such error.
    pub failed: usize,
    pub error: Option<std::io::Error>,
}

impl Segments {
    /// How many of the leading `packets` one segmented send carries: equal
    /// sizes, then at most one shorter, at most 64 and 65507 bytes in all.
    /// An empty datagram is never in a run: segmentation would not send it.
    pub fn run<T: AsRef<[u8]>>(packets: &[T]) -> usize {
        let Some(size) = packets.first().map(|p| p.as_ref().len()) else {
            return 0;
        };
        if size == 0 {
            return 1;
        }
        let (mut count, mut total) = (0, 0);
        for len in packets.iter().take(64).map(|p| p.as_ref().len()) {
            if len > size || len == 0 || total + len > 65507 {
                break;
            }
            count += 1;
            total += len;
            if len < size {
                break;
            }
        }
        count.max(1)
    }
    /// Send `packets` to `peer`. An error loses only the datagrams it hit:
    /// the caller counts them and goes on.
    pub fn send<T: AsRef<[u8]>>(
        &mut self,
        socket: &UdpSocket,
        packets: &[T],
        peer: SocketAddr,
    ) -> Sent {
        let mut sent = Sent::default();
        let mut rest = packets;
        while !rest.is_empty() {
            let count = if self.offload {
                Self::run(rest)
            } else {
                rest.len().min(64)
            };
            let (run, tail) = rest.split_at(count);
            rest = tail;
            if self.offload && run.len() > 1 {
                let expected: usize = run.iter().map(|p| p.as_ref().len()).sum();
                match self.send_run(socket, run, peer) {
                    Ok(bytes) if bytes == expected => {
                        sent.datagrams += run.len();
                        sent.bytes += bytes;
                        continue;
                    }
                    // UDP batches are atomic. Report an unexpected partial write
                    // without retrying packets that may have left the socket.
                    Ok(bytes) => {
                        tracing::warn!(bytes, expected, "the socket sent part of a UDP batch");
                        sent.failed += run.len();
                        sent.error =
                            Some(std::io::Error::other("the socket sent part of a UDP batch"));
                        continue;
                    }
                    Err(error) if UNSEGMENTED.contains(&error) => {
                        self.offload = false;
                        tracing::warn!(
                            code = error.0,
                            "UDP segmentation unavailable for WebRTC. Check the network driver if sending stalls"
                        );
                    }
                    // Nothing of the run went. One by one, as before
                    // segmentation, a full buffer or a route that comes back
                    // loses only the datagrams it hits.
                    Err(_) => {}
                }
            }
            // All packets here are due and for this peer. sendmmsg may accept
            // only a prefix, so count it once and try the rest individually.
            #[cfg(target_os = "linux")]
            let run = if !self.offload && run.len() > 1 {
                self.system_calls += 1;
                let accepted =
                    crate::platform::send_many(socket, peer, None, run.iter().map(AsRef::as_ref));
                let (submitted, remaining) = run.split_at(accepted);
                sent.datagrams += accepted;
                sent.bytes += submitted.iter().map(|p| p.as_ref().len()).sum::<usize>();
                remaining
            } else {
                run
            };
            for packet in run {
                self.system_calls += 1;
                match socket.send_to(packet.as_ref(), peer) {
                    Ok(_) => {
                        sent.datagrams += 1;
                        sent.bytes += packet.as_ref().len();
                    }
                    Err(error) => {
                        sent.failed += 1;
                        sent.error = Some(error);
                    }
                }
            }
        }
        sent
    }
    /// One segmented send of a [`Segments::run`], segmented at its first
    /// datagram's size. The error is the native socket error.
    fn send_run<T: AsRef<[u8]>>(
        &mut self,
        socket: &UdpSocket,
        packets: &[T],
        peer: SocketAddr,
    ) -> std::result::Result<usize, Code> {
        // A run is at most 65507 bytes, so its first datagram's size fits.
        let size = packets[0].as_ref().len() as u32;
        let segmented = Segmented::prepare(&mut self.segmented, peer, size, None);
        let mut buffers = ArrayVec::<_, 64>::new();
        for packet in packets {
            buffers.push(IoSlice::new(packet.as_ref()));
        }
        self.system_calls += 1;
        send_message(socket, &buffers, &segmented.address, &segmented.control)
    }
}

/// The control data and address of one segmented send, kept so a frame's
/// batches rebuild them only when the peer, the first packet's size or the
/// source changes.
pub(super) struct Segmented {
    peer: SocketAddr,
    size: u32,
    source: Option<IpAddr>,
    control: Ancillary,
    address: socket2::SockAddr,
}

impl Segmented {
    /// Control data is native and reused as-is across an entire run.
    fn prepare(
        slot: &mut Option<Self>,
        peer: SocketAddr,
        size: u32,
        source: Option<IpAddr>,
    ) -> &Self {
        if slot
            .as_ref()
            .is_none_or(|s| s.peer != peer || s.size != size || s.source != source)
        {
            let mut control = Ancillary::default();
            #[cfg(not(target_os = "macos"))]
            control.segment(size);
            if let Some(ip) = source {
                control.source(ip);
            }
            *slot = Some(Self {
                peer,
                size,
                source,
                control,
                address: socket2::SockAddr::from(peer),
            });
        }
        slot.as_ref().unwrap()
    }
}

/// One datagram to `peer`, from `source` when it is known. The error is the native socket error.
pub(super) fn send_from(
    socket: &UdpSocket,
    packet: &[u8],
    peer: SocketAddr,
    source: Option<IpAddr>,
) -> std::result::Result<usize, Code> {
    let Some(source) = source else {
        return socket
            .send_to(packet, peer)
            .map_err(|e| Code(e.raw_os_error().unwrap_or(INVALID.0)));
    };
    let mut control = Ancillary::default();
    #[cfg(target_os = "macos")]
    crate::platform::check_source(source)?;
    control.source(source);
    send_message(
        socket,
        &[IoSlice::new(packet)],
        &socket2::SockAddr::from(peer),
        &control,
    )
}
