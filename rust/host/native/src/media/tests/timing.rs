//! Linux loopback comparison. Run just this ignored test with the optimized
//! fixture profile. Identical encoded H.264, 1,200-byte UDP, GF8 with 20%
//! parity and AES-GCM. One sender and one receiver, one picture in flight.
//! Count CPU time on those two threads, including socket calls. Delay ends
//! when the receiver hands off the frame, before draining trailing parity.
use super::{
    Description, Frame, MediaSuite, Output, PictureHead, PictureKind, Pictures, Receiver, Socket,
    StreamRole, Track, Video, Zeroizing, chroma, codec, connection, dg, socket,
};
use butterpollo_media_policy::packet::{SlabPool, VideoPacketizer};
use butterpollo_stream::stream::reconnect_harness::access_unit;
use nightjar_gamestream::video::{self, VideoConfig, VideoReceiver, VideoSink};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::sync_channel,
    },
    time::{Duration, Instant},
};

struct Allocations;
thread_local! {static COUNT:Cell<Option<u64>>=const{Cell::new(None)};}
// SAFETY: all memory operations go directly to the system allocator. This
// counter is thread-local and needs no heap storage of its own.
unsafe impl GlobalAlloc for Allocations {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            if let Some(n) = count.get() {
                count.set(Some(n + 1))
            }
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATIONS: Allocations = Allocations;

fn cpu() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes one timespec to the supplied valid pointer.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) },
        0
    );
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[derive(Default)]
pub(super) struct Cost {
    pub(super) time: u64,
    pub(super) allocations: u64,
}
impl Cost {
    pub(super) fn measure<T>(&mut self, work: impl FnOnce() -> T) -> T {
        COUNT.set(Some(0));
        let before = cpu();
        let result = work();
        self.time += cpu() - before;
        self.allocations += COUNT.replace(None).unwrap();
        result
    }
}

#[derive(Default)]
struct FrameSink(Option<video::Frame>);
impl VideoSink for FrameSink {
    fn frame(&mut self, frame: video::Frame) -> Result<(), video::Frame> {
        self.0 = Some(frame);
        Ok(())
    }
    fn signal(&mut self, _: video::VideoSignal) {}
}

const WARM: u32 = 50;
const COUNTED: u32 = 1000;
const PACKETS: usize = 24;

#[test]
#[ignore = "Linux loopback timing on a quiet machine"]
fn native_stream_timing() {
    for native in [false, true, true, false] {
        measure(native);
    }
}

fn measure(native: bool) {
    let (host, client) = (socket(), socket());
    let from = host.local_addr().unwrap();
    let to = client.local_addr().unwrap();
    let socket = Socket::new(host).unwrap();
    let keys = |role, peer| connection(Zeroizing::new([47; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (sealer, _) = keys(StreamRole::Host, to);
    let (_, opener) = keys(StreamRole::Client, from);
    let out = Output::new(socket.clone(), to, sealer);
    let period = Duration::from_secs_f64(1. / 120.);
    out.configure(80_000, 256, period);
    let mut packets = Pictures::default();
    let mut legacy = VideoPacketizer {
        sequence: 0,
        iv_counter: 0,
        frame: 1,
        packet_size: 1152,
        fec_percent: 20,
        min_fec: 0,
        key: Some([47; 16]),
    };
    let pool = SlabPool::default();
    let mut refused = None;
    let data = [true, false].map(|key| {
        let mut bytes = access_unit(0, key);
        bytes.resize(22_000, 13);
        bytes
    });
    let origin = Instant::now();
    let now = || origin.elapsed().as_nanos() as u64;
    let encoded = AtomicU64::new(0);
    let (done, received) = sync_channel(1);
    let mut host_cost = Cost::default();
    let (client_cost, mut times) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut receiver = Receiver::new(opener);
            let mut stream = Video::new(1, 1);
            let mut moon = VideoReceiver::new(VideoConfig {
                format: 1,
                packet_size: 1152,
                app_version: [7, 1, 431, -1],
                rfi: false,
                pyrowave_records: false,
                early_chunks: false,
                colorspace: video::COLORSPACE_REC_709,
                encryption_key: Some([47; 16]),
                capture_timing: false,
            });
            let mut sink = FrameSink::default();
            let mut cost = Cost::default();
            let mut times = Vec::with_capacity(COUNTED as usize);
            let mut buf = [0; dg::FIRST_DATAGRAM];
            for index in 1..=WARM + COUNTED {
                if index == WARM + 1 {
                    cost = Cost::default();
                }
                let mut ready = None;
                cost.measure(|| {
                    for _ in 0..PACKETS {
                        let n = client.recv(&mut buf).unwrap();
                        assert_eq!(n, buf.len());
                        let at = now() / 1000;
                        if native {
                            let (header, dg::Part::Shard(shard, bytes)) =
                                receiver.open(&mut buf, at).unwrap()
                            else {
                                panic!()
                            };
                            if let Some(frame) = stream.push(header, shard, bytes, at) {
                                ready = Some(now());
                                assert_eq!(frame.number, index);
                                stream.recycle(frame);
                            }
                        } else {
                            moon.receive(&buf, at, &mut sink);
                            if let Some(frame) = sink.0.take() {
                                ready = Some(now());
                                moon.frame_decoded(frame.frame_type);
                                moon.recycle(frame);
                            }
                        }
                    }
                });
                let latency =
                    ready.expect("every picture delivered") - encoded.load(Ordering::Acquire);
                if index > WARM {
                    times.push(latency);
                }
                done.send(()).unwrap();
            }
            (cost, times)
        });
        for number in 1..=WARM + COUNTED {
            let key = number == 1;
            let payload = &data[usize::from(!key)];
            if number == WARM + 1 {
                host_cost = Cost::default();
            }
            host_cost.measure(|| {
                encoded.store(now(), Ordering::Release);
                if native {
                    let frame = Frame {
                        track: Track { id: 1, epoch: 1 },
                        number,
                        period,
                        rate_bps: 10_000_000_000,
                        fec: 20,
                        data: payload.into(),
                        head: PictureHead {
                            kind: if key {
                                PictureKind::Keyframe
                            } else {
                                PictureKind::Follows
                            },
                            reference: number - 1,
                            captured_us: now() / 1000,
                            description: key.then_some(Description {
                                codec: codec::H264,
                                bits: 8,
                                chroma: chroma::YUV420,
                                width: 1280,
                                height: 720,
                                rate_millihz: 120000,
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                    };
                    assert!(packets.send(&out, frame, || true).unwrap());
                } else {
                    let (count, _, blocks) = legacy
                        .conventional_blocks_slab_pooled_with_options(
                            payload,
                            key,
                            false,
                            number * 750,
                            0,
                            Default::default(),
                            Some(&pool),
                        )
                        .unwrap();
                    assert_eq!(count, PACKETS);
                    for block in blocks {
                        let block = block.unwrap();
                        socket
                            .send(to, block.as_bytes(), block.stride(), &mut refused)
                            .unwrap();
                        pool.give(block);
                    }
                }
            });
            received.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        worker.join().unwrap()
    });
    times.sort_unstable();
    let n = times.len();
    let mean = |total: u64| total as f64 / n as f64;
    eprintln!(
        "{} n={n} CPU us host={:.2} client={:.2} allocations host={:.3} client={:.3} encoded-to-ready us median={:.2} p99={:.2}",
        if native { "native" } else { "Moonlight" },
        mean(host_cost.time) / 1000.,
        mean(client_cost.time) / 1000.,
        mean(host_cost.allocations),
        mean(client_cost.allocations),
        times[n / 2] as f64 / 1000.,
        times[n * 99 / 100] as f64 / 1000.
    );
}

mod input;
