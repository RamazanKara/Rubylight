//! Paced UDP packet transmission loop and route/MTU monitoring for PyroWave video frames.

use super::*;
use crate::video_send::{link_watch::RouteScope, recovery};
use butterpollo_media_policy::{
    network_pacing::{self, ClientPath, Pacer, RecvBurst},
    wifi_keepawake::GapKeepAwake,
};
use butterpollo_win_graphics::timing::Timer;
use butterpollo_win_io::net::{Batch, BatchDropDelta, Link};

pub(super) fn run(
    shared: &Slot,
    socket: Arc<ReplySocket>,
    current: Arc<Session>,
    config: Config,
    host: Shared,
    start: Instant,
) -> Result<()> {
    let _priority =
        crate::video_send::send_priority(config.boolean("video_send_mmcss_only", false));
    let pacing_config = recovery::PacingConfig::from_config(&config, true);
    let timer = Timer::new()?;
    let mut batch = Batch::default();
    batch.gso_fallback_batches = Some(current.stats.gso_fallback_batches.clone());
    batch.dont_fragment = crate::stream::video_refuses_fragmentation();
    batch.waits = Some(Default::default());
    let mut pacer = Pacer::new(Instant::now());
    // The client can lose its port hint on a roam, but cannot gain one mid-stream.
    let mut recv_burst = RecvBurst::new(
        if current.client_link_mbps() > 0 && !current.client_wireless() && pacing_config.wan_pacing
        {
            current.config.client_recv_buf_kib
        } else {
            0
        },
        pacer.due(),
    );
    let mut route_check = RouteCheck::new(Instant::now());
    let mut send_buffer = SendBuffer::default();
    // The route lookup runs on its own thread, not between frames here.
    let link_watch = crate::video_send::link_watch::LinkWatch::default();
    let mut keepawake = GapKeepAwake::default();
    while !shared.stop.load(Ordering::Acquire)
        && !current.stopping()
        && !host.stop.load(Ordering::Acquire)
    {
        let frame = {
            let mut ready = shared.ready.lock().unwrap();
            if ready.frame.is_none()
                && !std::mem::take(&mut ready.wake_idle)
                && !shared.stop.load(Ordering::Acquire)
                && !current.stopping()
                && !host.stop.load(Ordering::Acquire)
            {
                let target = keepawake
                    .last_peer()
                    .and_then(|fb| current.active_video_peer(fb));
                if let Some(due) = keepawake.next_due(current.wifi_keepawake_ms(), target) {
                    if Instant::now() < due {
                        let _ = shared.ready_signal.reset();
                        ready.timed_wait = true;
                        drop(ready);
                        let _ = timer.until_or_signals(
                            due.min(Instant::now() + shared.idle_wait),
                            &shared.ready_signal,
                            Some(&shared.stop_signal),
                        );
                        ready = shared.ready.lock().unwrap();
                        ready.timed_wait = false;
                        ready.wake_idle = false;
                    }
                } else {
                    ready = shared
                        .ready_changed
                        .wait_timeout(ready, shared.idle_wait)
                        .unwrap()
                        .0;
                    ready.wake_idle = false;
                }
            }
            if shared.stop.load(Ordering::Acquire)
                || current.stopping()
                || host.stop.load(Ordering::Acquire)
            {
                break;
            }
            let frame = ready.frame.take();
            ready.sending |= frame.is_some();
            frame
        };
        let Some(mut frame) = frame else {
            let interval_ms = current.wifi_keepawake_ms();
            if interval_ms > 0 {
                let target = keepawake
                    .last_peer()
                    .and_then(|fb| current.active_video_peer(fb));
                if let Some(peer) = keepawake.due(Instant::now(), interval_ms, target) {
                    let _ = socket.send_to(&rubylight_protocol::wifi_keepawake::DATAGRAM, peer);
                }
            }
            continue;
        };
        let dequeued = Instant::now();
        // One frame's send may wait about a picture period for room in a full
        // socket (a busy CPU keeps it full for tens of milliseconds); then the
        // rest of this picture is abandoned rather than spreading its holes.
        batch.begin_frame(network_pacing::frame_send_wait(
            current.stream_mode().period(),
        ));
        let report = route_check.due(Instant::now(), frame.peer);
        let route = link_watch.get(frame.peer);
        let client = client_path(&current);
        let scope = RouteScope::of(frame.peer.ip());
        let pace = pace_with(
            &current,
            pacing_config,
            frame.kbps,
            client,
            frame.packet_size,
            route,
            scope,
        );
        // Even when the packetizer hands off one block at a time, charge the whole
        // picture (including parity and encryption) before admitting its first block.
        let planned = frame.wire_bytes;
        let picture = recovery::picture_pace(
            &current,
            pace,
            false, // PyroWave intra pictures use the ordinary burst policy.
            Some(planned as u64),
            (frame.wire_frame, true),
            dequeued,
            &mut recv_burst,
            &mut pacer,
        );
        let bps = picture.bps;
        let pipeline_slots = if bps >= 1_500_000_000 { 2 } else { 1 };
        send_buffer.fit_for_frame(&socket, bps, planned, pipeline_slots);
        if report {
            let demand = demand_bps(planned, frame.interval);
            crate::video_send::check_route_mtu(
                &current,
                frame.packet_size,
                link_watch.mtu(frame.peer),
            );
            network_pacing::report_rate(
                &current.launch.warnings,
                bps,
                demand,
                0, // PyroWave caps are hard limits; no encoder-bitrate floor.
            );
            if bps < demand {
                tracing::warn!(
                    pacing_bps = bps,
                    wire_demand_bps = demand,
                    client_pace_bps = client.pace_bps,
                    "PyroWave wire demand exceeds the available pace; lower bitrate or enable host bitrate adaptation"
                );
            }
        }
        let mut sent = 0;
        let mut sent_packets = 0;
        let mut first_sent = None;
        let mut pacing_wait = Duration::ZERO;
        let mut send_time = Duration::ZERO;
        let mut batches = 0usize;
        let drops_before = batch.drops();
        let waits_before = batch.waits.expect("pacing waits are enabled");
        let system_calls_before = batch.system_calls;
        let ipv6 = crate::video_send::peer_is_ipv6(frame.peer.ip());
        let wire_overhead = crate::video_send::peer_wire_overhead(ipv6, frame.peer);
        let tunnelled = scope.tunnelled();
        current
            .stats
            .video_frame
            .store(u64::from(frame.wire_frame) + 1, Ordering::Release);
        // Shorten the waits between the same small batches. Keep software pacing
        // even at line rate for a burst, so earlier batches still set its deadline.
        let batch_bps = picture.capped_bps.unwrap_or(bps).min(bps);
        let line_rate = network_pacing::is_line_rate(
            batch_bps,
            route.bps,
            pacing_config.paces_as_wireless(&current, route),
            pacing_config.manual_pacing_kbps,
        );
        let mut handed = std::mem::take(&mut frame.blocks).into_iter();
        let mut stalled = false;
        while let Some(block) = handed
            .next()
            .or_else(|| frame.streamed.then(|| next_block(shared)).flatten())
        {
            let stride = block.slab.stride();
            let total_in_block = block.slab.len();
            let mut offset = 0;
            let limit = batch_limit(batch_bps, stride, wire_overhead);
            while offset < total_in_block {
                if shared.stop.load(Ordering::Acquire)
                    || current.stopping()
                    || host.stop.load(Ordering::Acquire)
                {
                    return Ok(());
                }
                let mut send_at = Instant::now();
                if !line_rate && pacer.due() > send_at {
                    timer.until_paced_or_signal(pacer.due(), &shared.stop_signal)?;
                    if shared.stop.load(Ordering::Acquire)
                        || current.stopping()
                        || host.stop.load(Ordering::Acquire)
                    {
                        return Ok(());
                    }
                    let after_wait = Instant::now();
                    pacing_wait += after_wait.saturating_duration_since(send_at);
                    send_at = after_wait;
                }
                let count = Batch::slab_count(total_in_block - offset, stride, limit);
                let chunk = block.slab.range_bytes(offset, count);
                let batch_before = batch.drops();
                let bytes = batch.send_slab(&socket, chunk, stride, count, frame.peer)?;
                let left = batch.sent_packets();
                let sent_mask = batch.last_sent_mask();
                if sent_mask != 0
                    && let Some(ledger) = current.transport_ledger_for(frame.peer)
                {
                    ledger.record_sequential_slab(
                        chunk,
                        stride,
                        count,
                        sent_mask,
                        wire_overhead,
                        send_at,
                    );
                }
                let finished = Instant::now();
                if left > 0 {
                    keepawake.note_send(finished, frame.peer);
                }
                send_time += finished.saturating_duration_since(send_at);
                batches += 1;
                first_sent.get_or_insert(finished);
                sent += bytes;
                sent_packets += left;
                let paced_bytes = bytes
                    + if tunnelled {
                        left * crate::video_send::TUNNEL_OVERHEAD
                    } else {
                        0
                    };
                pacer.sent(finished, paced_bytes, left, ipv6, bps);
                recv_burst.sent(finished, paced_bytes, left, ipv6, picture.capped_bps);
                current
                    .stats
                    .packets
                    .fetch_add(left as u64, Ordering::Relaxed);
                current
                    .stats
                    .bytes
                    .fetch_add(bytes as u64, Ordering::Relaxed);
                offset += count;
                // Stop sending the rest of this picture if the route is down or
                // the socket stayed full for this whole frame's wait.
                let batch_drops = batch.drops_since(batch_before);
                if batch_drops.any()
                    && (batch_drops.route_unavailable > 0 || batch.frame_wait_spent())
                {
                    stalled = true;
                    break;
                }
            }
            shared.pool.give(block.slab);
            if stalled {
                break;
            }
        }
        if stalled {
            discard_rest(shared, handed, frame.streamed);
        }
        batch.end_frame();
        let sent_at = Instant::now();
        let frame_drops = batch.drops_since(drops_before);
        let wire_bytes = (sent + sent_packets * wire_overhead) as u64;
        let after = batch.waits.expect("pacing waits are enabled");
        tracing::trace!(target: "pacing", frame=frame.wire_frame, packets=sent_packets,
            batches, wire_bytes, pacing_bps=bps,
            packetizer_queue_us=micros(frame.packetized.saturating_duration_since(frame.polled)),
            queue_wait_us=micros(dequeued.saturating_duration_since(frame.prepared)),
            pacing_wait_us=micros(pacing_wait), send_us=micros(send_time),
            first_send_us=micros(first_sent.unwrap_or(sent_at).saturating_duration_since(start)),
            last_send_us=micros(sent_at.saturating_duration_since(start)),
            system_calls=batch.system_calls-system_calls_before,
            writable_waits=after.count-waits_before.count,
            writable_wait_us=micros(after.elapsed-waits_before.elapsed),
            dropped=frame_drops.dropped, stream_id=%current.launch.id, "send");
        // The next frame's blocks may leave as they are built.
        let abandoned = {
            let mut ready = shared.ready.lock().unwrap();
            ready.sending = false;
            std::mem::take(&mut ready.abandoned) || stalled
        };
        if frame_drops.any() {
            host_dropped(&current, frame.wire_frame, sent_packets, frame_drops);
        }
        // What left for the client, which the link-rate controller weighs the
        // client's loss reports against.
        current.record_link_sent(frame.wire_frame, sent_packets, wire_bytes);
        // The packetizer dropped the rest of it (and counted it dropped): no
        // frame was sent.
        if abandoned {
            current
                .timing_report
                .record(|| butterpollo_session::session::timing_report::Sample {
                    wire: frame.wire_frame,
                    epoch: 0,
                    path: current.roams(),
                    clock: start,
                    at: sent_at,
                    stamps: None,
                    first: first_sent,
                    rtp: Some(frame.timestamp),
                    bytes: frame.payload_bytes,
                    kind: frame.kind,
                    abandoned: true,
                    shards: None,
                });
            continue;
        }
        current
            .stats
            .latency_us
            .store(frame.latency, Ordering::Relaxed);
        if current.stats.frames.fetch_add(1, Ordering::Relaxed) == 0 {
            crate::stream::first_picture::sent(&current);
        }
        let period = current.stream_mode().period();
        // A frame with packets dropped on send never had its last packet sent.
        let stamps = frame
            .claim
            .filter(|_| frame_drops.dropped == 0)
            .map(|claim| {
                let mut stamps = claim.sent(
                    frame.polled,
                    frame.packetized,
                    first_sent.unwrap_or(sent_at),
                    sent_at,
                );
                stamps.prepared = frame.prepared;
                stamps
            });
        {
            let mut performance = current.stats.performance.lock().unwrap();
            performance.record_timing(
                sent_at,
                butterpollo_media_policy::performance::Timing {
                    period,
                    encode: frame.latency,
                    host: frame.processing,
                    age: frame.age,
                    sent: micros(sent_at.saturating_duration_since(frame.claimed)),
                },
                sent as u64,
            );
            if let (Some(stamps), Some(claim)) = (&stamps, frame.claim) {
                performance.record_stages(
                    stamps,
                    crate::video_send::moonlight_us(Some(claim.key), frame.packetized),
                );
            }
        }

        current
            .timing_report
            .record(|| butterpollo_session::session::timing_report::Sample {
                wire: frame.wire_frame,
                epoch: 0,
                path: current.roams(),
                clock: start,
                at: sent_at,
                stamps,
                first: first_sent,
                rtp: Some(frame.timestamp),
                bytes: frame.payload_bytes,
                kind: frame.kind,
                abandoned: frame_drops.dropped != 0,
                shards: None,
            });
        if let Some(stamps) = &stamps {
            current.record_sent(frame.wire_frame, frame.timestamp, stamps, start);
        }
    }
    Ok(())
}

/// The next block of the streamed frame being sent, waiting while the
/// packetizer builds it; none once the frame is complete or abandoned.
pub(super) fn next_block(shared: &Slot) -> Option<SentBlock> {
    let mut ready = shared.ready.lock().unwrap();
    loop {
        if let Some(block) = ready.blocks.pop_front() {
            return Some(block);
        }
        if !ready.open || ready.abandoned || shared.stop.load(Ordering::Acquire) {
            return None;
        }
        ready = shared
            .ready_changed
            .wait_timeout(ready, Duration::from_millis(20))
            .unwrap()
            .0;
    }
}

/// The blocks of a stalled frame nobody will send go back to the pool: the
/// rest of those handed over with it and, for a frame handed over block by
/// block, every later block the packetizer still builds. Left queued they
/// keep [`Ready::idle`] false for the rest of the session, so no later frame
/// leaves block by block, and they never return to the pool.
pub(super) fn discard_rest(shared: &Slot, handed: impl Iterator<Item = SentBlock>, streamed: bool) {
    for block in handed {
        shared.pool.give(block.slab);
    }
    if streamed {
        while let Some(block) = next_block(shared) {
            shared.pool.give(block.slab);
        }
    }
}

/// Serializes the slow read-compare-resize path across every sender sharing the
/// process-wide video socket, so two concurrent resizes cannot leave one sender
/// caching a larger size than the kernel actually retained.
static SEND_BUFFER_LOCK: Mutex<()> = Mutex::new(());

/// The video socket's send buffer, sized to the pace
/// ([`network_pacing::paced_send_buffer`]). The socket is shared by every
/// session and each sender thread owns one of these, so the size only ever
/// grows: a falling pace, or a second session at a lower pace, never shrinks
/// the shared socket under a session another thread already sized it for.
pub(crate) struct SendBuffer {
    /// Payload bytes the socket can hold. The socket starts at the floor.
    size: usize,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    capped: bool,
    /// The first resize is logged at info, a refused size once at warn.
    logged: bool,
    refused: bool,
}

impl Default for SendBuffer {
    fn default() -> Self {
        Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            capped: false,
            size: butterpollo_win_io::net::SEND_BUFFER_DEFAULT,
            logged: false,
            refused: false,
        }
    }
}

/// Linux reports twice the granted payload budget, including kernel accounting.
fn payload_capacity(socket: &socket2::SockRef<'_>) -> std::io::Result<usize> {
    let bytes = socket.send_buffer_size()?;
    Ok(if cfg!(target_os = "linux") {
        bytes / 2
    } else {
        bytes
    })
}

impl SendBuffer {
    /// The size the socket needs at `bps`, if it grows past the last one
    /// asked for. Never shrinks the process-wide shared video socket below
    /// `SEND_BUFFER_DEFAULT` (4 MiB), so subsequent stock Moonlight sessions
    /// keep full burst headroom; and never shrinks it at all mid-flight: the
    /// kernel size is the max over every active session's pace.
    fn wanted(&self, bps: u64) -> Option<usize> {
        let size = network_pacing::paced_send_buffer(bps)
            .max(butterpollo_win_io::net::SEND_BUFFER_DEFAULT);
        (size > self.size.max(butterpollo_win_io::net::SEND_BUFFER_DEFAULT)).then_some(size)
    }

    /// [`Self::wanted`] plus room for the whole frame with `pipeline_slots`
    /// frames in flight beside it, clamped to [`network_pacing::SEND_BUFFER_CEILING`].
    fn wanted_for_frame(
        &self,
        bps: u64,
        frame_wire_bytes: usize,
        pipeline_slots: usize,
    ) -> Option<usize> {
        let size = network_pacing::paced_send_buffer(bps)
            .max(
                pipeline_slots
                    .saturating_add(1)
                    .saturating_mul(frame_wire_bytes),
            )
            .clamp(
                butterpollo_win_io::net::SEND_BUFFER_DEFAULT,
                network_pacing::SEND_BUFFER_CEILING,
            );
        (size > self.size.max(butterpollo_win_io::net::SEND_BUFFER_DEFAULT)).then_some(size)
    }

    pub(crate) fn fit(&mut self, socket: &std::net::UdpSocket, bps: u64) {
        if let Some(size) = self.wanted(bps) {
            self.apply(socket, bps, size);
        }
    }

    pub(crate) fn fit_for_frame(
        &mut self,
        socket: &std::net::UdpSocket,
        bps: u64,
        frame_wire_bytes: usize,
        pipeline_slots: usize,
    ) {
        if let Some(size) = self.wanted_for_frame(bps, frame_wire_bytes, pipeline_slots) {
            self.apply(socket, bps, size);
        }
    }

    fn apply(&mut self, socket: &std::net::UdpSocket, bps: u64, size: usize) {
        // Once a resize found the kernel ceiling, avoid probing it every picture.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self.capped {
            return;
        }
        let _resize = SEND_BUFFER_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let socket = socket2::SockRef::from(socket);
        // Re-read the kernel size under the process-wide lock: another sender may
        // have already raised this shared socket to (or past) `size`. Grow-only
        // means adopt that actual size here instead of setting a smaller one back
        // under it, and never resize if the current kernel size cannot be read.
        let kernel = match payload_capacity(&socket) {
            Ok(kernel) => kernel,
            Err(error) => {
                if !self.refused {
                    self.refused = true;
                    tracing::warn!(bytes = size, %error, "video send buffer size unreadable");
                }
                return;
            }
        };
        if kernel >= size {
            self.size = kernel;
            return;
        }
        // Record the size only once the kernel took it and read-back confirms the
        // resulting size: recording first or on read-back error would mask a partial
        // or failed resize and prevent retrying.
        #[cfg(target_os = "macos")]
        let resized = butterpollo_win_io::net::grow_send_buffer(&socket, kernel, size);
        #[cfg(any(windows, target_os = "linux"))]
        let resized = socket.set_send_buffer_size(size);
        match resized {
            Ok(()) => {
                let Ok(actual) = payload_capacity(&socket) else {
                    return;
                };
                self.size = actual;
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if actual < size {
                    self.capped = true;
                    #[cfg(target_os = "linux")]
                    tracing::debug!(
                        requested = size,
                        granted = actual,
                        "video send buffer limited by net.core.wmem_max"
                    );
                    #[cfg(target_os = "macos")]
                    tracing::debug!(
                        requested = size,
                        granted = actual,
                        "Darwin limited the video send buffer"
                    );
                }
                if !self.logged {
                    self.logged = true;
                    tracing::info!(bytes = actual, pacing_bps = bps, "video send buffer sized");
                }
            }
            Err(error) if !self.refused => {
                self.refused = true;
                tracing::warn!(bytes = size, %error, "video send buffer not resized");
            }
            Err(_) => {}
        }
    }
}

/// How often the sender routes its client's address again.
const ROUTE_INTERVAL: Duration = Duration::from_secs(2);

/// When the sender routes its client's address again: every [`ROUTE_INTERVAL`], and at
/// once for a new address (a roam), whose path takes another route, as H.26x video does.
struct RouteCheck {
    due: Instant,
    /// The address last routed.
    routed: Option<SocketAddr>,
}

impl RouteCheck {
    fn new(now: Instant) -> Self {
        Self {
            due: now,
            routed: None,
        }
    }

    /// Whether to route again now, to send to `peer`.
    fn due(&mut self, now: Instant, peer: SocketAddr) -> bool {
        if !crate::video_send::recovery::new_route(&mut self.routed, peer) && now < self.due {
            return false;
        }
        self.due = now + ROUTE_INTERVAL;
        true
    }
}

/// The client's hints, until it roams away from the path they describe.
fn client_path(current: &Session) -> ClientPath {
    ClientPath {
        link_bps: u64::from(current.client_link_mbps()) * 1_000_000,
        pace_bps: u64::from(current.client_pace_mbps()) * 1_000_000,
    }
}

/// The pace for picture `wire_frame` of `kbps` on `route`.
#[cfg(test)]
fn pace(current: &Session, config: &Config, kbps: u32, wire_frame: u32, route: Link) -> u64 {
    let pace = pace_with(
        current,
        recovery::PacingConfig::from_config(config, true),
        kbps,
        client_path(current),
        current.config.packet_size,
        route,
        RouteScope::Lan,
    );
    current.keyframe_loss_bps(pace.bps, pace.safe, wire_frame, true)
}

/// The capped pace and the faster wired pace a complete picture may qualify for.
fn pace_with(
    current: &Session,
    pacing: recovery::PacingConfig,
    kbps: u32,
    client: ClientPath,
    packet_size: usize,
    route: Link,
    scope: RouteScope,
) -> recovery::Pace {
    // Use a stable budget so different scene sizes cannot continually
    // reset the controller's feedback window. Warn on actual wire demand.
    let period = current.stream_mode().period();
    let needed = network_pacing::pyrowave_wire_rate_bps_for_header(
        current.bitrate.load(Ordering::Acquire),
        packet_size,
        current.config.pyrowave_records,
        period,
        butterpollo_media_policy::pyrowave::frame_header_bytes(current.config.capture_timing),
    );
    let uncapped = network_pacing::pyrowave_route_rate_bps_following_client(
        pacing.manual_pacing_kbps,
        kbps,
        route.bps,
        pacing.paces_as_wireless(current, route),
        needed,
        client,
        pacing.follow_client_link,
    );
    let base = network_pacing::apply_recv_buf_pace_cap(
        uncapped,
        pacing.manual_pacing_kbps,
        pacing.recv_buf_kib(current.config.client_recv_buf_kib),
        kbps,
        needed,
    );
    let paced = current.video_pacing_bps(base, needed);
    let safe = network_pacing::pyrowave_route_rate_bps(
        0,
        kbps,
        route.bps,
        true,
        needed,
        ClientPath {
            pace_bps: 0,
            ..client
        },
    )
    .min(needed.saturating_add(needed / 10).max(1_000_000));
    // A wired host alone says nothing about a Wi-Fi client's last hop. Require
    // both ports, and never override the client's calibrated ceiling or a loss latch.
    // RecvBurst's half-grant limit assumes at least 1408 bytes per datagram.
    // Smaller packets can each still cost the receiver a full page plus sk_buff.
    let datagram = packet_size
        + 16
        + if current.config.encryption & 2 != 0 {
            32
        } else {
            0
        };
    let burst_bps = (base < uncapped
        && datagram >= 1408
        && pacing.wan_pacing
        && !scope.is_wan()
        && route.bps > 0
        && !route.wireless
        && client.link_bps > 0
        && !current.client_wireless()
        && !current.automatic_pacing_enabled()
        && network_pacing::recv_burst_suits(current.config.client_recv_buf_kib, needed, period)
        && !current.keyframe_loss_active())
    .then(|| current.adaptive_pacing_bps(uncapped))
    .filter(|&burst| burst > paced);
    recovery::Pace {
        bps: paced,
        needed,
        safe,
        burst_bps,
        fixed_cap_bps: None,
    }
}

/// The socket refused packets of this frame. Unless only the network route is
/// unavailable, that is the host's loss rather than the network's: the client's
/// report of the frame is not counted against the link, and the link-rate
/// controller counts it as a send loss (E3).
fn host_dropped(current: &Session, wire_frame: u32, sent_packets: usize, drops: BatchDropDelta) {
    if drops.route_only() {
        current.keyframe_abandoned_route(wire_frame, sent_packets > 0);
        current.launch.warnings.event(
            "network_send",
            crate::video_send::recovery::ROUTE_UNAVAILABLE_WARNING,
            butterpollo_session::session::EVENT_PERIOD,
        );
        return;
    }
    current.keyframe_abandoned_as(wire_frame, drops.refused > 0);
    current.request_send_loss_recovery();
    if drops.oversized > 0 {
        // The path's MTU refused the datagrams, not a transient socket error.
        crate::video_send::oversized_warning(current);
    }
    if drops.refused > 0 {
        current.launch.warnings.event("network_send", "The PC could not send the video fast enough (its CPU or network adapter fell behind), so PyroWave video packets were dropped and the client may stutter. Close other work on the PC, or lower the bitrate, resolution or frame rate. The log includes the socket error code.", butterpollo_session::session::EVENT_PERIOD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    #[test]
    fn a_roam_routes_the_new_path_at_once() {
        let now = Instant::now();
        let (old, new): (SocketAddr, SocketAddr) = (
            "192.0.2.1:9".parse().unwrap(),
            "198.51.100.4:9".parse().unwrap(),
        );
        let mut check = RouteCheck::new(now);
        assert!(check.due(now, old), "the first picture");
        assert!(!check.due(now + Duration::from_millis(10), old));
        assert!(check.due(now + Duration::from_millis(20), new), "a roam");
        assert!(!check.due(now + Duration::from_millis(30), new));
        assert!(check.due(now + Duration::from_millis(20) + ROUTE_INTERVAL, new));
    }

    /// The limit varies per Linux network namespace. An independent socket
    /// measures what the kernel grants for the same request.
    fn grant(requested: usize) -> usize {
        #[cfg(target_os = "linux")]
        {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let socket = socket2::SockRef::from(&socket);
            socket.set_send_buffer_size(requested).unwrap();
            socket.send_buffer_size().unwrap() / 2
        }
        #[cfg(target_os = "macos")]
        {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let socket = socket2::SockRef::from(&socket);
            // Probe independently from the floor upwards, stopping at Darwin's cap.
            for mib in 1..=(requested >> 20) {
                if socket.set_send_buffer_size(mib << 20).is_err() {
                    break;
                }
            }
            socket.send_buffer_size().unwrap()
        }
        #[cfg(windows)]
        {
            requested
        }
    }

    /// The video socket's buffer follows the pace in whole MiB steps above the
    /// shared video socket's 4 MiB default, grows only, and never shrinks
    /// below that default or back under a size another session raised it to.
    #[test]
    fn the_send_buffer_follows_the_pace_and_is_set_only_on_a_change() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut buffer = SendBuffer::default();
        assert_eq!(buffer.wanted(400_000_000), None, "H.26x rates: the floor");
        assert_eq!(
            buffer.wanted(1_750_000_000),
            None,
            "rates at or below 4 MiB span keep the shared 4 MiB floor"
        );
        assert_eq!(buffer.wanted(3_600_000_000), Some(5 << 20));
        buffer.fit(&socket, 3_600_000_000);
        let kernel = payload_capacity(&socket2::SockRef::from(&socket)).unwrap();
        assert!(kernel >= grant(5 << 20), "{kernel}");
        assert_eq!(
            buffer.size, kernel,
            "cached size is the kernel's actual size"
        );
        let planned = SendBuffer {
            size: 5 << 20,
            ..Default::default()
        };
        assert_eq!(planned.wanted(3_800_000_000), None, "the same step");
        assert_eq!(planned.wanted(4_500_000_000), Some(6 << 20));
        // The pace falls back (a send loss): grow-only, so the size this
        // session already raised the socket to stays; it never returns to
        // (or below) the 4 MiB shared default mid-session.
        buffer.fit(&socket, 500_000_000);
        assert_eq!(buffer.size, kernel);
        // A second session's sender on the same shared socket: its lower pace
        // must not shrink the kernel size the first session raised, and its
        // own record adopts the shared size instead of fighting over it.
        let mut other = SendBuffer::default();
        other.fit(&socket, 500_000_000);
        let kernel = payload_capacity(&socket2::SockRef::from(&socket)).unwrap();
        assert!(
            kernel >= grant(5 << 20),
            "{kernel}: the lower pace shrank nothing"
        );
        // A pace wanting the size already there adopts the kernel size
        // instead of setting it again.
        other.fit(&socket, 3_600_000_000);
        assert_eq!(other.size, kernel);
        assert_eq!(other.wanted(500_000_000), None);

        // Frame-aware sizing reserves the planned whole frame for every
        // pipeline slot above the pace's buffer, grows only, saturates
        // instead of overflowing, and clamps to the 32 MiB ceiling.
        let framed_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let frame_wire = 8 << 20;
        let mut framed = SendBuffer::default();
        assert_eq!(
            framed.wanted_for_frame(400_000_000, frame_wire, 0),
            Some(8 << 20),
            "one frame with no pipeline slot"
        );
        assert_eq!(
            framed.wanted_for_frame(400_000_000, frame_wire, 1),
            Some(16 << 20),
            "two frames at the floor pace"
        );
        assert_eq!(
            framed.wanted_for_frame(400_000_000, frame_wire, 2),
            Some(24 << 20),
            "two pipeline slots"
        );
        framed.fit_for_frame(&framed_socket, 500_000_000, frame_wire, 1);
        let kernel = payload_capacity(&socket2::SockRef::from(&framed_socket)).unwrap();
        assert!(kernel >= grant(16 << 20), "{kernel}");
        assert_eq!(framed.size, kernel);
        framed.fit_for_frame(&framed_socket, 400_000_000, frame_wire, 2);
        assert!(framed.size >= grant(24 << 20), "{}", framed.size);
        // A lower frame need does not shrink the shared socket.
        let grown = framed.size;
        framed.fit_for_frame(&framed_socket, 400_000_000, 1 << 20, 1);
        assert_eq!(framed.size, grown);
        // Arithmetic saturates at the format ceiling instead of overflowing.
        let fresh = SendBuffer::default();
        let ceiling = network_pacing::SEND_BUFFER_CEILING;
        assert_eq!(
            fresh.wanted_for_frame(400_000_000, usize::MAX, 2),
            Some(ceiling)
        );
        assert_eq!(
            fresh.wanted_for_frame(400_000_000, usize::MAX, usize::MAX),
            Some(ceiling)
        );
        // The pace's own buffer still wins when it is the larger term.
        assert_eq!(
            fresh.wanted_for_frame(3_600_000_000, 1024, 1),
            Some(5 << 20)
        );
    }

    /// Concurrent senders sharing one socket must serialize their resize so a
    /// smaller pace cannot overwrite a larger size and leave the larger sender
    /// caching more than the kernel retained.
    #[test]
    fn concurrent_send_buffer_fits_never_shrink_the_shared_socket() {
        let high = grant(24 << 20);
        let low = grant(16 << 20);
        for _ in 0..8 {
            let socket = Arc::new(std::net::UdpSocket::bind("127.0.0.1:0").unwrap());
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let high_socket = socket.clone();
            let low_socket = socket.clone();
            let high_barrier = barrier.clone();
            let low_barrier = barrier.clone();
            let high_thread = thread::spawn(move || {
                let mut buffer = SendBuffer::default();
                high_barrier.wait();
                buffer.fit_for_frame(&high_socket, 500_000_000, 8 << 20, 2);
                buffer.size
            });
            let low_thread = thread::spawn(move || {
                let mut buffer = SendBuffer::default();
                low_barrier.wait();
                buffer.fit_for_frame(&low_socket, 500_000_000, 8 << 20, 1);
                buffer.size
            });
            let high_size = high_thread.join().unwrap();
            let low_size = low_thread.join().unwrap();
            let kernel = payload_capacity(&socket2::SockRef::from(socket.as_ref())).unwrap();
            assert!(
                kernel >= high,
                "kernel {kernel} must keep the larger growth, high cached {high_size}"
            );
            assert!(
                high_size <= kernel && low_size <= kernel,
                "cached sizes {high_size}/{low_size} must not exceed kernel {kernel}"
            );
            assert!(high_size >= high, "high sender cached {high_size}");
            assert!(low_size >= low, "low sender cached {low_size}");
        }
    }

    #[test]
    fn half_rate_pictures_use_their_own_interval_but_keep_their_full_wire_size() {
        let period = Duration::from_secs_f64(1.0 / 120.0);
        let wire = frame_wire_bytes(2800, 1392, true, 60);
        assert_eq!(wire, 4_200_000);
        let pace = 2_375_000_000;
        let half_rate = demand_bps(wire, period * 2);
        let full_rate = demand_bps(wire, period);
        assert!(half_rate.abs_diff(2_016_000_000) < 1_000);
        assert!(full_rate.abs_diff(4_032_000_000) < 1_000);
        assert!(half_rate < pace && full_rate > pace);
    }

    fn small_buffer_session(fixture: &Fixture, client_wireless: bool) -> Arc<Session> {
        let session = Session::new(
            fixture.launch(fixture.client(0), Role::Stream),
            butterpollo_media_policy::rtsp::Negotiated {
                codec: 3,
                pyrowave_records: true,
                bitrate_kbps: 30_000,
                pyrowave_client_link_mbps: 1000,
                pyrowave_client_pace_mbps: 600,
                encryption: 2,
                client_recv_buf_kib: 208,
                client_wireless,
                ..Default::default()
            },
        );
        session.bitrate.store(30_000, Ordering::Release);
        session.configure_keyframe_loss(true);
        session
    }

    #[test]
    fn only_a_known_wired_lan_can_skip_the_small_buffer_cap() {
        let fixture = Fixture::new();
        let session = small_buffer_session(&fixture, false);
        let wired = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let auto = recovery::PacingConfig::from_config(&Config::default(), true);
        let select = |s: &Session, route, scope, config| {
            pace_with(s, config, 30_000, client_path(s), 1392, route, scope)
        };
        let lan = RouteScope::Lan;
        let pace = select(&session, wired, lan, auto);
        assert_eq!(pace.bps, 79_872_000);
        assert_eq!(pace.burst_bps, Some(600_000_000));
        let wifi = Link {
            wireless: true,
            ..wired
        };
        let off = recovery::PacingConfig {
            wan_pacing: false,
            ..auto
        };
        for excluded in [
            select(&session, wifi, lan, auto),
            select(&small_buffer_session(&fixture, true), wired, lan, auto),
            select(&session, Link::default(), lan, auto),
            select(&session, wired, RouteScope::Wan, auto),
            select(&session, wired, RouteScope::Tunnelled, auto),
            select(&session, wired, lan, off),
        ] {
            assert_eq!(excluded.burst_bps, None);
        }
        assert_eq!(select(&session, wired, lan, off).bps, 600_000_000);
        session.configure_automatic_pacing(true);
        assert_eq!(select(&session, wired, lan, auto).burst_bps, None);
        session.configure_automatic_pacing(false);
        session.roamed("198.51.100.4".parse().unwrap(), Instant::now());
        assert_eq!(select(&session, wired, lan, auto).burst_bps, None);
    }

    /// Off in the console, whichever end is on Wi-Fi; the older `off` stays slower there.
    #[test]
    fn off_is_off_for_pyrowave_over_wifi_too() {
        let fixture = Fixture::new();
        let wired = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let wifi = Link {
            wireless: true,
            ..wired
        };
        let rate = |client_wireless, route, pacing: &str| {
            let session = small_buffer_session(&fixture, client_wireless);
            let config = Config::parse(&format!("packet_pacing = {pacing}")).unwrap();
            let config = recovery::PacingConfig::from_config(&config, true);
            // A device that has not measured its pace yet.
            let client = ClientPath {
                pace_bps: 0,
                ..client_path(&session)
            };
            pace_with(
                &session,
                config,
                30_000,
                client,
                1392,
                route,
                RouteScope::Lan,
            )
            .bps
        };
        let cable = rate(false, wired, "none");
        for (client_wireless, route) in [(false, wifi), (true, wired), (true, wifi)] {
            assert_eq!(rate(client_wireless, route, "none"), cable);
            assert!(rate(client_wireless, route, "off") < cable / 2);
        }
    }

    #[test]
    fn small_datagrams_keep_the_cap_even_when_their_wire_bytes_fit() {
        let fixture = Fixture::new();
        let session = small_buffer_session(&fixture, false);
        session.bitrate.store(35_000, Ordering::Release);
        let config = recovery::PacingConfig::from_config(&Config::default(), true);
        let route = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let client = client_path(&session);
        let lan = RouteScope::Lan;
        let select = |size| pace_with(&session, config, 35_000, client, size, route, lan);
        // 110 encrypted packets at 512 bytes fit on the wire (68,860 bytes), but
        // their 110 page allocations plus sk_buffs exceed the doubled 208 KiB grant.
        assert_eq!(select(512).burst_bps, None);
        assert_eq!(select(1360).burst_bps, Some(600_000_000));
    }

    #[test]
    fn pyrowave_charges_the_whole_picture_and_preserves_the_next_deadline() {
        let fixture = Fixture::new();
        let session = small_buffer_session(&fixture, false);
        let config = recovery::PacingConfig::from_config(&Config::default(), true);
        let route = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let client = client_path(&session);
        let lan = RouteScope::Lan;
        let select = || pace_with(&session, config, 30_000, client, 1392, route, lan);
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        let mut burst = RecvBurst::new(208, now);
        let pace = select();
        for (frame, packets, rate) in [
            (1, 80, pace.bps), // The first block fits, the whole picture does not.
            (2, 60, 600_000_000),
            (3, 60, pace.bps), // Two such pictures exceed the 16 ms byte budget.
        ] {
            let overhead = network_pacing::overhead(false);
            let wire = frame_wire_bytes(packets, 1392, true, overhead);
            let picture = recovery::picture_pace(
                &session,
                pace,
                false,
                Some(wire as u64),
                (frame, true),
                now,
                &mut burst,
                &mut pacer,
            );
            assert_eq!(picture.bps, rate);
            if frame == 2 {
                pacer.sent(now, 1440 * packets, packets, false, rate);
                burst.sent(now, 1440 * packets, packets, false, picture.capped_bps);
            }
        }
        assert!(pacer.due() >= now + Duration::from_millis(8));
        session.keyframe_abandoned(3);
        assert_eq!(select().burst_bps, None);
    }

    /// A client's link and pace hints pace a PyroWave stream until the client roams:
    /// the new path is paced as for a client that sent none.
    #[test]
    fn a_roamed_clients_old_link_hints_no_longer_pace_pyrowave() {
        let fixture = crate::state::test_support::Fixture::new();
        let stream = |link, pace| {
            let session = Session::new(
                fixture.launch(fixture.client(0), Role::Stream),
                butterpollo_media_policy::rtsp::Negotiated {
                    codec: 3,
                    bitrate_kbps: 40_000,
                    pyrowave_client_link_mbps: link,
                    pyrowave_client_pace_mbps: pace,
                    ..Default::default()
                },
            );
            session.bitrate.store(40_000, Ordering::Release);
            session.configure_keyframe_loss(true);
            session
        };
        let config = Config::default();
        let route = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let unhinted = pace(&stream(0, 0), &config, 40_000, 1, route);
        let session = stream(50, 45);
        assert_eq!(pace(&session, &config, 40_000, 1, route), 45_000_000);
        assert_ne!(unhinted, 45_000_000);
        session.roamed("198.51.100.4".parse().unwrap(), Instant::now());
        session.new_network_path();
        assert_eq!(
            (
                client_path(&session).link_bps,
                client_path(&session).pace_bps
            ),
            (0, 0)
        );
        assert_eq!(pace(&session, &config, 40_000, 2, route), unhinted);
    }

    /// A latched `KeyframeLoss` must slow an unhinted PyroWave stream: before
    /// the fix, `safe` equalled `base` and a socket-refused keyframe changed
    /// neither the rate nor the packet burst size.
    #[test]
    fn a_latched_keyframe_loss_paces_an_unhinted_pyrowave_stream_slower() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = Session::new(
            fixture.launch(fixture.client(0), Role::Stream),
            butterpollo_media_policy::rtsp::Negotiated {
                codec: 3,
                bitrate_kbps: 40_000,
                ..Default::default()
            },
        );
        session.bitrate.store(40_000, Ordering::Release);
        session.configure_keyframe_loss(true);
        let config = Config::default();
        let route = Link {
            bps: 1_000_000_000,
            ..Default::default()
        };
        let needed = network_pacing::pyrowave_wire_rate_bps(
            40_000,
            session.config.packet_size,
            session.config.pyrowave_records,
            session.stream_mode().period(),
        );
        // Frame 1 registers the keyframe, then the socket refuses it.
        assert_eq!(pace(&session, &config, 40_000, 1, route), 800_000_000);
        session.keyframe_abandoned(1);
        assert!(session.keyframe_loss_active());
        assert_eq!(
            pace(&session, &config, 40_000, 2, route),
            needed + needed / 10
        );
    }

    /// Review 2026-10-29: packets the socket refused were counted as the
    /// network's loss when the client reported the frame, and never as the
    /// host's.
    #[test]
    fn a_frame_the_socket_refused_is_the_hosts_loss() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = Session::new(
            fixture.launch(fixture.client(0), Role::Stream),
            butterpollo_media_policy::rtsp::Negotiated {
                codec: 3,
                pyrowave_records: true,
                bitrate_kbps: 400_000,
                ..Default::default()
            },
        );
        host_dropped(
            &session,
            7,
            1,
            BatchDropDelta {
                dropped: 1,
                ..Default::default()
            },
        );
        assert_eq!(session.stats.frames_lost_on_send.load(Ordering::Relaxed), 1);
        assert_eq!(
            session.stats.send_loss_recoveries.load(Ordering::Relaxed),
            1
        );
        assert!(session.keyframe_loss.lock().unwrap().is_abandoned(7));
        assert!(!session.keyframe_loss.lock().unwrap().is_abandoned(8));
        // Review 2026-10-29: and the link-rate controller counts it as a send
        // loss (E3): three such frames lower the bitrate.
        session.configure_link_rate(true, 0);
        for frame in 1..=60 {
            session.record_link_sent(frame, 300, 420_000);
        }
        session.stats.video_frame.store(70, Ordering::Release);
        for frame in 50..=52 {
            host_dropped(
                &session,
                frame,
                1,
                BatchDropDelta {
                    dropped: 1,
                    ..Default::default()
                },
            );
        }
        let (from, to) = session
            .tick_link_rate(
                Instant::now() + Duration::from_millis(200),
                Duration::from_millis(10),
            )
            .expect("three frames the socket refused lower the bitrate");
        assert!(to < from, "{from} -> {to}");
        assert_eq!(session.info()["link_rate"]["state"], "limited");
    }

    #[test]
    fn route_unavailable_does_not_penalize_pyrowave_link_rate_or_latch() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = Session::new(
            fixture.launch(fixture.client(0), Role::Stream),
            butterpollo_media_policy::rtsp::Negotiated {
                codec: 3,
                pyrowave_records: true,
                bitrate_kbps: 400_000,
                configured_bitrate_kbps: 400_000,
                ..Default::default()
            },
        );
        let config = Config::default();
        session.configure_keyframe_loss(true);
        session.keyframe_loss.lock().unwrap().sending_at(
            1,
            true,
            Instant::now()
                - butterpollo_media_policy::keyframe_loss::STARTUP_WINDOW
                - Duration::from_millis(50),
        );
        session.configure_link_rate(true, 0);
        session.record_link_sent(1, 300, 420_000);
        for frame in 2..=5u32 {
            let _ = pace(&session, &config, 400_000, frame, Link::default());
            session.record_link_sent(frame, 300, 420_000);
        }
        std::thread::sleep(Duration::from_millis(20));
        let _ = pace(&session, &config, 400_000, 6, Link::default());
        session.record_link_sent(6, 300, 420_000);

        let route_only = BatchDropDelta {
            dropped: 12,
            route_unavailable: 12,
            ..Default::default()
        };
        for frame in 7..=17u32 {
            let _ = pace(&session, &config, 400_000, frame, Link::default());
            session.record_link_sent(frame, 1, 1_400);
            host_dropped(&session, frame, 1, route_only);
        }
        for frame in 18..=22u32 {
            let _ = pace(&session, &config, 400_000, frame, Link::default());
            host_dropped(&session, frame, 0, route_only);
        }
        let _ = pace(&session, &config, 400_000, 23, Link::default());
        session.record_link_sent(23, 300, 420_000);
        session.stats.video_frame.store(30, Ordering::Release);

        // Delayed 0x5502 coarse-block reports for frames 7..=9 after 11 partial frames + clean
        // frame 23 rotate both 8-slot `abandoned` and `keyframes` rings must still be ignored via
        // `route_outages` without latching or stepping down LinkRate.
        for frame in 7..=9u32 {
            let mut report = [0u8; 21];
            report[..4].copy_from_slice(&frame.to_be_bytes());
            for (offset, word) in [(4, 11u16), (10, 10), (12, 2), (14, 7), (16, 1)] {
                report[offset..offset + 2].copy_from_slice(&word.to_be_bytes());
            }
            report[18] = 20;
            report[19] = 0;
            report[20] = 3;
            session.record_fec_status(&report);
            assert!(
                session.keyframe_loss.lock().unwrap().is_abandoned(frame),
                "frame {frame}"
            );
        }

        assert!(!session.keyframe_loss_active());
        assert!(!session.keyframe_loss_ever_latched());
        assert_eq!(
            session.tick_link_rate(
                Instant::now() + Duration::from_millis(200),
                Duration::from_millis(10)
            ),
            None
        );
        assert_eq!(session.link_rate_snapshot()["state"], "full");
        assert_eq!(session.link_rate_snapshot()["steps_down"], 0);
        assert_eq!(session.stats.frames_lost_on_send.load(Ordering::Relaxed), 0);
        assert_eq!(
            session.stats.send_loss_recoveries.load(Ordering::Relaxed),
            0
        );
        let warnings = serde_json::to_string(&session.launch.warnings.snapshot()).unwrap();
        assert!(
            warnings.contains(crate::video_send::recovery::ROUTE_UNAVAILABLE_WARNING),
            "warnings={warnings}"
        );
    }

    #[test]
    fn pyrowave_follows_multi_gigabit_client_link_unless_disabled() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = Session::new(
            fixture.launch(fixture.client(0), Role::Stream),
            butterpollo_media_policy::rtsp::Negotiated {
                codec: 3,
                pyrowave_records: true,
                bitrate_kbps: 400_000,
                pyrowave_client_link_mbps: 2500,
                ..Default::default()
            },
        );
        session.bitrate.store(400_000, Ordering::Release);
        session.configure_keyframe_loss(true);
        let route = Link {
            bps: 2_500_000_000,
            ..Default::default()
        };

        let mut config = Config::default();
        assert_eq!(pace(&session, &config, 400_000, 1, route), 2_375_000_000);

        config
            .values
            .insert("pacing_follow_client_link".into(), "false".into());
        assert_eq!(pace(&session, &config, 400_000, 2, route), 950_000_000);
    }

    #[test]
    fn pace_with_uses_capped_packet_size_rather_than_raw_config_packet_size() {
        let fixture = crate::state::test_support::Fixture::new();
        let negotiated = butterpollo_media_policy::rtsp::Negotiated {
            codec: 3,
            pyrowave_records: false,
            bitrate_kbps: 700_000,
            packet_size: 1392,
            ..Default::default()
        };
        let session = Session::new(fixture.launch(fixture.client(0), Role::Stream), negotiated);
        session.bitrate.store(700_000, Ordering::Release);
        session.configure_keyframe_loss(true);

        let route = Link {
            bps: 2_500_000_000,
            ..Default::default()
        };
        let pacing =
            crate::video_send::recovery::PacingConfig::from_config(&Config::default(), true);
        let client = client_path(&session);
        let lan = RouteScope::Lan;
        let rate = |size| pace_with(&session, pacing, 700_000, client, size, route, lan).bps;
        let uncapped = rate(1392);
        let capped = rate(1024);
        let expected_needed = network_pacing::pyrowave_wire_rate_bps(
            700_000,
            1024,
            false,
            session.stream_mode().period(),
        );
        assert_eq!(
            capped,
            network_pacing::pyrowave_route_rate_bps_following_client(
                pacing.manual_pacing_kbps,
                700_000,
                route.bps,
                false,
                expected_needed,
                client_path(&session),
                pacing.follow_client_link,
            )
        );
        // Smaller packet size carries higher packet-header overhead per Mbps of payload.
        assert!(
            capped > uncapped,
            "capped={capped} must reflect 1024-byte header overhead over uncapped={uncapped}"
        );
    }
}
