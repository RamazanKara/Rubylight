//! Same-machine cost of taking the same AVC pictures from loopback UDP
//! through opening and reassembly. Time and count the reader only. The
//! sender, fixtures, and comparisons run outside the measured intervals.
#![cfg(all(target_os = "linux", feature = "native-connection"))]
use nightjar_core::{
    session::net::BatchReceiver,
    stream_settings::VIDEO_FORMAT_H264,
    video::{Frame, VideoConfig, VideoReceiver, VideoSignal, VideoSink},
};
use nightjar_native::media::{Receiver, Video};
use rubylight_protocol::native::{
    datagram::{HEADER_BYTES, Part, PartHead, TAG_BYTES, kind},
    picture::{Description, KEYFRAME, PictureHead, PictureKind, Shard, codec},
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_media::{Sealer, Zeroizing, connection},
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    net::UdpSocket,
    time::Duration,
};
#[allow(dead_code)]
mod golden {
    pub mod host;
    pub mod net;
}
use golden::host::{self, VideoFrame, VideoHost};

const SHARD: usize = 1136;
const WARM: u32 = 60;
const N: u32 = 1000;
struct Counting;
thread_local! {static CALLS:Cell<usize>=const {Cell::new(0)};}
#[global_allocator]
static COUNTING: Counting = Counting;

// SAFETY: this wrapper passes every pointer, size and layout straight to System.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc_zeroed(l) }
    }
}
fn cpu() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: time is writable and the kernel fills it before success.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) },
        0
    );
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}
struct Socket {
    tx: UdpSocket,
    rx: UdpSocket,
    batch: BatchReceiver,
}
impl Socket {
    fn new() -> Self {
        let bind = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let (tx, rx) = (bind(), bind());
        tx.connect(rx.local_addr().unwrap()).unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let batch = BatchReceiver::new(&rx, 1200, false);
        Self { tx, rx, batch }
    }
    fn measure(
        &mut self,
        packets: &[Vec<u8>],
        mut receive: impl FnMut(&mut [u8], bool),
    ) -> (u64, usize) {
        for packet in packets {
            self.tx.send(packet).unwrap();
        }
        let mut left = packets.len();
        CALLS.set(0);
        let start = cpu();
        while left != 0 {
            let count = self.batch.receive(&self.rx).unwrap();
            assert!(count > 0);
            for i in 0..count {
                receive(self.batch.datagram_mut(i), i + 1 == count);
            }
            left -= count;
        }
        (cpu() - start, CALLS.get())
    }
}
struct Output(Option<Frame>);
impl VideoSink for Output {
    fn frame(&mut self, f: Frame) -> Result<(), Frame> {
        self.0 = Some(f);
        Ok(())
    }
    fn signal(&mut self, _: VideoSignal) {}
}

fn native(seal: &Sealer, n: u32, key: bool, payload: &[u8]) -> Vec<Vec<u8>> {
    let head = if key {
        PictureHead {
            kind: PictureKind::Keyframe,
            description: Some(Description {
                width: 1280,
                height: 720,
                bits: 8,
                codec: codec::H264,
                ..Default::default()
            }),
            ..Default::default()
        }
    } else {
        PictureHead::default()
    };
    let (b, len) = head.encode().unwrap();
    let mut picture = [&b[..len], payload].concat();
    let size = picture.len().next_multiple_of(SHARD);
    let padding = (size - picture.len()) as u16;
    picture.resize(size, 0);
    picture
        .as_chunks::<SHARD>()
        .0
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let mut data = vec![0; HEADER_BYTES];
            data.extend_from_slice(
                &PartHead {
                    track: 1,
                    epoch: 1,
                    kind: kind::PICTURE,
                    flags: if key { KEYFRAME } else { 0 },
                }
                .encode(),
            );
            data.extend_from_slice(
                &Shard {
                    picture: n,
                    data: (size / SHARD) as u8,
                    padding,
                    blocks: 1,
                    index: i as u8,
                    ..Default::default()
                }
                .encode(),
            );
            data.extend_from_slice(part);
            data.resize(data.len() + TAG_BYTES, 0);
            seal.seal(&mut data).unwrap();
            data
        })
        .collect()
}

#[derive(Default)]
struct Cost {
    ns: Vec<u64>,
    allocations: usize,
}
impl Cost {
    fn push(&mut self, n: u32, (ns, calls): (u64, usize)) {
        if n > WARM {
            self.ns.push(ns);
            self.allocations += calls;
        }
    }
    fn report(mut self, label: &str) {
        self.ns.sort_unstable();
        let n = self.ns.len();
        eprintln!(
            "{label} {n} pictures, reader CPU ns per picture mean {} p50 {} p99 {}, allocations {}",
            self.ns.iter().sum::<u64>() / n as u64,
            self.ns[n / 2],
            self.ns[99 * n / 100],
            self.allocations
        );
        assert_eq!(self.allocations, 0);
    }
}

#[test]
fn encrypted_loopback_receiver_cost() {
    let mut socket = Socket::new();
    let end = |role| {
        connection(
            Zeroizing::new([2; 32]),
            MediaSuite::Aes128Gcm,
            role,
            socket.rx.local_addr().unwrap(),
        )
    };
    let seal = end(StreamRole::Host).0;
    let mut receiver = Receiver::new(end(StreamRole::Client).1);
    let mut video = Video::new(1, 1);
    let mut sender = VideoHost::new(SHARD + 16, 0);
    sender.key = Some([3; 16]);
    let mut classic = VideoReceiver::new(VideoConfig {
        format: VIDEO_FORMAT_H264,
        packet_size: SHARD + 16,
        app_version: [7, 1, 431, -1],
        rfi: false,
        pyrowave_records: false,
        early_chunks: false,
        colorspace: 1,
        encryption_key: sender.key,
        capture_timing: false,
    });
    let mut rng = golden::net::Rng::new(42);
    let mut a = Cost::default();
    let mut b = Cost::default();
    let mut output = Output(None);
    for n in 1..=WARM + N {
        let now = u64::from(n) * 16_667;
        let key = n % 60 == 1;
        let payload = host::bitstream::h264(&mut rng, key, 24 * 1024, false);
        let packets = native(&seal, n, key, &payload);
        let classic_packets = sender.encode(&VideoFrame::new(
            payload.clone(),
            if key { host::FRAME_IDR } else { host::FRAME_P },
            n * 1500,
        ));
        assert_eq!(classic_packets.len(), packets.len());
        let mut complete = None;
        // Alternate the order to share cache and scheduling effects.
        for first in [n % 2 == 0, n % 2 != 0] {
            if first {
                a.push(
                    n,
                    socket.measure(&classic_packets, |bytes, last| {
                        classic.receive_in_batch(bytes, now, last, &mut output)
                    }),
                );
            } else {
                b.push(
                    n,
                    socket.measure(&packets, |bytes, _| {
                        let (h, Part::Shard(s, d)) = receiver.open(bytes, now).unwrap() else {
                            panic!()
                        };
                        if let Some(frame) = video.push(h, s, d, now) {
                            complete = Some(frame);
                        }
                    }),
                );
            }
        }
        let picture = complete.unwrap();
        let frame = output.0.take().unwrap();
        assert_eq!(frame.number, n);
        assert_eq!(picture.number, n);
        assert_eq!(picture.data.as_slice(), payload);
        // GameStream leaves zero padding after an AVC picture, through the
        // final full-size RTP packet. Check both the payload and every pad byte.
        let (avc, padding) = frame.data.as_slice().split_at(payload.len());
        assert_eq!(avc, payload);
        assert!(padding.len() < SHARD && padding.iter().all(|&b| b == 0));
        video.recycle(picture);
        classic.recycle(frame);
    }
    a.report("Moonlight");
    b.report("Native");
}
