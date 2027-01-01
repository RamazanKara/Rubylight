//! The bandwidth test a device runs before a stream, without the HTTP around it.

use crate::state::Shared;
use butterpollo_media_policy::bandwidth_probe::{self as probe, Limiter};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// Why a device may not test now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeRefused {
    /// A stream runs or starts.
    Streaming,
    /// The device tested just now, or used up what it may send: it can ask again after this.
    Wait(Duration),
}

/// Whether the device `client` may test with `bytes` now, and if so, counts it in `limiter`. A stream
/// that runs or starts is checked first.
pub fn admit(
    h: &Shared,
    limiter: &Mutex<Limiter>,
    client: &str,
    bytes: u32,
) -> Result<(), ProbeRefused> {
    let busy = {
        let mut sessions = h.sessions.lock().unwrap();
        let expired = sessions.expire();
        let busy = streaming(&sessions);
        drop(sessions);
        drop(expired);
        busy
    };
    if busy {
        return Err(ProbeRefused::Streaming);
    }
    limiter
        .lock()
        .unwrap()
        .admit(
            butterpollo_session::state::device_uuid(client),
            bytes,
            Instant::now(),
        )
        .map_err(ProbeRefused::Wait)
}

/// The data of an admitted test of `bytes`, cut short by a stream on `h`.
pub fn data(h: &Shared, bytes: u32) -> ProbeBody<impl Fn() -> bool + Send + Unpin + 'static> {
    ProbeBody::new(
        bytes as usize,
        Instant::now() + probe::MAX_DURATION,
        stream_starts(h),
    )
}

/// Whether a stream runs or starts, which a probe must not compete with.
pub fn streaming(sessions: &crate::state::Sessions) -> bool {
    !sessions.active.is_empty() || !sessions.pending.is_empty()
}
/// Whether a stream runs or starts on `h` now, for a probe body to stop at.
pub fn stream_starts(h: &Shared) -> impl Fn() -> bool + Send + Unpin + 'static {
    let h = h.clone();
    move || streaming(&h.sessions.lock().unwrap())
}
/// How much of the body is made at a time.
pub const PROBE_CHUNK_BYTES: usize = 64 * 1024;

/// The bandwidth probe's body: incompressible random bytes streamed in small
/// chunks until `remaining` is sent, the deadline passes, or `busy` says a
/// stream runs or starts.
pub struct ProbeBody<F> {
    remaining: usize,
    offset: usize,
    deadline: Instant,
    busy: F,
    chunk: Vec<u8>,
    rng: u64,
    next_busy_check: Instant,
}
impl<F: Fn() -> bool> ProbeBody<F> {
    pub fn new(remaining: usize, deadline: Instant, busy: F) -> Self {
        Self {
            remaining,
            offset: 0,
            deadline,
            busy,
            chunk: Vec::new(),
            rng: rand::random::<u64>() | 1,
            next_busy_check: Instant::now(),
        }
    }

    fn next_u64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn fill_chunk(&mut self) {
        let len = self.remaining.min(PROBE_CHUNK_BYTES);
        self.chunk.resize(len, 0);
        let (chunks, tail_dst) = self.chunk.as_chunks_mut::<8>();
        for word in chunks {
            *word = Self::next_u64(&mut self.rng).to_le_bytes();
        }
        if !tail_dst.is_empty() {
            let tail = Self::next_u64(&mut self.rng).to_le_bytes();
            tail_dst.copy_from_slice(&tail[..tail_dst.len()]);
        }
        self.offset = 0;
    }

    #[cfg(test)]
    fn recheck_now(&mut self) {
        self.next_busy_check = Instant::now();
    }
}
impl<F: Fn() -> bool + Unpin> tokio::io::AsyncRead for ProbeBody<F> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        // The body ends early at the deadline, or when a stream runs or
        // starts: the client times what arrived (busy check throttled to 1 Hz).
        let now = Instant::now();
        if self.remaining > 0 && now >= self.next_busy_check {
            self.next_busy_check = now + std::time::Duration::from_secs(1);
            if (self.busy)() {
                tracing::info!(
                    unsent = self.remaining,
                    "bandwidth probe stopped for a stream"
                );
                self.remaining = 0;
            }
        }
        if self.remaining > 0 && now < self.deadline && buf.remaining() > 0 {
            if self.offset >= self.chunk.len() {
                self.fill_chunk();
            }
            let n = self
                .remaining
                .min(buf.remaining())
                .min(self.chunk.len() - self.offset);
            buf.put_slice(&self.chunk[self.offset..self.offset + n]);
            self.offset += n;
            self.remaining -= n;
        }
        std::task::Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    #[tokio::test]
    async fn probe_body_streams_small_chunks_without_upfront_4mib_allocation() {
        use tokio::io::AsyncReadExt;
        let max_bytes = butterpollo_media_policy::bandwidth_probe::MAX_BYTES as usize;
        let mut body = ProbeBody::new(max_bytes, Instant::now() + Duration::from_secs(60), || {
            false
        });
        assert!(body.chunk.is_empty());
        let mut buf = [0u8; 4096];
        let n = body.read(&mut buf).await.unwrap();
        assert_eq!(n, buf.len());
        assert!(body.chunk.len() <= PROBE_CHUNK_BYTES);
        let mut total = n;
        let mut rest = Vec::new();
        total += body.read_to_end(&mut rest).await.unwrap();
        assert_eq!(total, max_bytes);
        assert!(body.chunk.len() <= PROBE_CHUNK_BYTES);
        // Distinct chunks must not just repeat one small pattern.
        assert_ne!(
            &rest[..64],
            &rest[PROBE_CHUNK_BYTES..PROBE_CHUNK_BYTES + 64]
        );
    }

    #[test]
    fn the_body_ends_at_its_size_or_its_deadline() {
        use tokio::io::AsyncReadExt;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut full = vec![];
            let n = ProbeBody::new(probe::MAX_BYTES as usize, deadline, || false)
                .read_to_end(&mut full)
                .await
                .unwrap();
            assert_eq!(n, probe::MAX_BYTES as usize);
            let mut late = vec![];
            let n = ProbeBody::new(1 << 20, Instant::now(), || false)
                .read_to_end(&mut late)
                .await
                .unwrap();
            assert_eq!(n, 0, "past its deadline the body ends");
        });
    }

    #[test]
    fn the_body_stops_when_a_stream_runs_or_starts() {
        use tokio::io::AsyncReadExt;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let f = Fixture::new();
            let client = f.client(u32::MAX);
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut chunk = vec![0; 64 * 1024];

            // A launch that is still pending ends the body.
            let mut body =
                ProbeBody::new(probe::MAX_BYTES as usize, deadline, stream_starts(&f.host));
            assert_eq!(body.read(&mut chunk).await.unwrap(), chunk.len());
            let launch = f.launch(client.clone(), Role::Stream);
            f.host
                .sessions
                .lock()
                .unwrap()
                .pending
                .insert(launch.id.clone(), launch.clone());
            let mut rest = vec![];
            body.recheck_now();
            assert_eq!(body.read_to_end(&mut rest).await.unwrap(), 0);
            f.host.sessions.lock().unwrap().pending.remove(&launch.id);

            // So does a stream that is running.
            let mut body =
                ProbeBody::new(probe::MAX_BYTES as usize, deadline, stream_starts(&f.host));
            assert_eq!(body.read(&mut chunk).await.unwrap(), chunk.len());
            let session = f.session(client, Role::Stream);
            body.recheck_now();
            assert_eq!(body.read_to_end(&mut rest).await.unwrap(), 0);
            drop(session);

            // Consecutive reads inside the 1s check window reuse the cached idle check.
            let checks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let checks_ref = checks.clone();
            let mut throttled = ProbeBody::new(128 * 1024, deadline, move || {
                checks_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                false
            });
            assert_eq!(throttled.read(&mut chunk).await.unwrap(), chunk.len());
            assert_eq!(throttled.read(&mut chunk).await.unwrap(), chunk.len());
            assert_eq!(checks.load(std::sync::atomic::Ordering::Relaxed), 1);
        });
    }
}
