//! Run alone in a Linux network namespace with a rate limited loopback
//! interface. Compare the joint fixture to the same encoded frames over
//! Moonlight RTP and the same unthrottled generated body over paired HTTPS.
use super::*;
use butterpollo_media_policy::packet::{AudioPacketizer, VideoPacketizer};
use butterpollo_stream::{paired_https, tls};
use nightjar_gamestream::{
    audio::{AudioConfig, AudioEncryption, AudioOutput, AudioReceiver},
    video::{self, VideoConfig, VideoReceiver, VideoSink},
};
use std::{net::UdpSocket, sync::atomic::AtomicBool, thread};

const SIZE: u64 = 1 << 31;

struct Frames(Output, Option<video::FrameType>);
impl VideoSink for Frames {
    fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
        self.0.submit(&frame);
        self.1 = Some(frame.frame_type);
        Ok(())
    }
    fn signal(&mut self, _: video::VideoSignal) {}
}

fn legacy(out: Output, quit: Arc<AtomicBool>) {
    let udp = || UdpSocket::bind("127.0.0.1:0").unwrap();
    let (a, v, host) = (udp(), udp(), udp());
    let sound = a.local_addr().unwrap();
    let screen = v.local_addr().unwrap();
    a.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    v.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let epoch = out.clock.unwrap();
    let stamp = |mut data: Vec<u8>| {
        // The conventional video packetizer pads the tail up to a shard.
        data.extend_from_slice(format!("~ts!{:016x}", epoch.elapsed().as_micros()).as_bytes());
        data
    };
    thread::scope(|s| {
        let mut output = out.clone();
        let stopping = &quit;
        s.spawn(move || {
            let mut receiver = AudioReceiver::new(AudioConfig {
                packet_duration_ms: 5,
                encryption: Some(AudioEncryption {
                    key: [47; 16],
                    iv: [0; 16],
                }),
            });
            let mut buf = [0; 3000];
            while !stopping.load(Ordering::Relaxed) {
                if let Ok(n) = a.recv(&mut buf) {
                    receiver.receive(
                        &buf[..n],
                        epoch.elapsed().as_micros() as u64,
                        &mut |event| {
                            if let AudioOutput::Packet(data) = event {
                                output.play(Some(data));
                            }
                        },
                    );
                }
            }
        });
        s.spawn(move || {
            let mut receiver = VideoReceiver::new(VideoConfig {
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
            let mut sink = Frames(out, None);
            let mut buf = [0; 3000];
            while !stopping.load(Ordering::Relaxed) {
                if let Ok(n) = v.recv(&mut buf) {
                    receiver.receive(&buf[..n], epoch.elapsed().as_micros() as u64, &mut sink);
                    if let Some(kind) = sink.1.take() {
                        receiver.frame_decoded(kind);
                    }
                }
            }
        });
        let mut audio = AudioPacketizer::new([47; 16], 0, true, 5);
        let mut video = VideoPacketizer {
            sequence: 0,
            iv_counter: 0,
            frame: 1,
            packet_size: 1152,
            fec_percent: 20,
            min_fec: 0,
            key: Some([47; 16]),
        };
        let mut index = 0u32;
        while !quit.load(Ordering::Relaxed) {
            let data = stamp(vec![3; 7]);
            for _ in 0..2 {
                for packet in audio.encode(&data).unwrap() {
                    host.send_to(&packet, sound).unwrap();
                }
            }
            let key = index.is_multiple_of(100);
            let data = stamp(reconnect_harness::access_unit(0, key));
            for packet in video
                .encode_with_capture(&data, key, false, index * 900, 0, None)
                .unwrap()
            {
                host.send_to(&packet, screen).unwrap();
            }
            index += 1;
            thread::sleep(Duration::from_millis(10));
        }
    });
}

fn report(mut tracks: [Vec<u64>; 2], name: &str, phase: &str) {
    let stat = |v: &mut Vec<u64>| {
        v.sort_unstable();
        let n = v.len();
        assert!(n > 20, "not enough samples: {name}/{phase}");
        format!(
            "n={n} median={} p99={} max={}",
            v[n / 2],
            v[n * 99 / 100],
            v[n - 1]
        )
    };
    eprintln!(
        "{name} {phase} us picture {} sound {}",
        stat(&mut tracks[0]),
        stat(&mut tracks[1])
    );
}

fn line_bytes() -> u64 {
    // Inside the test's isolated Linux namespace, count all IP bytes
    // including the reverse direction and the QUIC handshakes.
    std::fs::read_to_string("/proc/net/dev")
        .unwrap()
        .lines()
        .find_map(|line| line.trim().strip_prefix("lo:"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

async fn measure(name: &str, client: Arc<Client<()>>, out: &Output) {
    tokio::time::sleep(Duration::from_secs(1)).await;
    *out.times.lock().unwrap() = Default::default();
    let baseline = line_bytes();
    let idle = Instant::now();
    tokio::time::sleep(Duration::from_secs(5)).await;
    eprintln!(
        "{name} stream alone {:.3} Mbit/s",
        (line_bytes() - baseline) as f64 * 8e-6 / idle.elapsed().as_secs_f64()
    );
    let take = || std::mem::take(&mut *out.times.lock().unwrap());
    report(take(), name, "idle");
    let stop = Arc::new(TransferCancel::new());
    let cancel = stop.clone();
    let received = Arc::new(AtomicUsize::new(0));
    let bytes = received.clone();
    let start = Instant::now();
    let work = tokio::task::spawn_blocking(move || {
        let result = client.download_file("x", SIZE, &mut Count(bytes), &mut |_, _| {}, &cancel);
        assert!(
            cancel.is_cancelled() && result.is_err(),
            "transfer ended early"
        );
    });
    let mut samples: [Vec<u64>; 2] = Default::default();
    let mut last = 0;
    let mut initial = 0;
    let mut after = [0; 2];
    for half in 1..=16 {
        let until = |ms| tokio::time::sleep_until((start + Duration::from_millis(ms)).into());
        if half == 9 {
            until(4300).await;
            let mut transition = take();
            eprintln!(
                "{name} transition picture={} sound={} max_us={:?}",
                transition[0].len(),
                transition[1].len(),
                transition.each_ref().map(|t| t.iter().max().copied())
            );
            for i in 0..2 {
                samples[i].append(&mut transition[i]);
                after[i] = samples[i].len();
            }
        }
        until(half * 500).await;
        let n = received.load(Ordering::Relaxed);
        let mut batch = take();
        eprintln!(
            "{name} ms={} file_mbps={:.3} pictures={} max_us={:?}",
            half * 500,
            (n - last) as f64 * 16e-6,
            batch[0].len(),
            batch[0].iter().max()
        );
        last = n;
        for i in 0..2 {
            samples[i].append(&mut batch[i]);
        }
        if half == 2 {
            initial = n;
            report(samples.clone(), name, "first-second");
        }
        if half == 8 {
            eprintln!("{name} change-line");
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let n = last;
    stop.cancel();
    work.await.unwrap();
    report(
        std::array::from_fn(|i| samples[i][after[i]..].to_vec()),
        name,
        "after-300ms",
    );
    report(samples, name, "busy");
    eprintln!(
        "{name} first bytes={initial} total bytes={n} rate={:.3} Mbit/s",
        n as f64 * 8e-6 / elapsed
    );
    assert!(n > initial && initial > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "isolated shaped loopback, run alone"]
async fn bulk_beside_timing() {
    eprintln!(
        "loopback Mbit/s={}",
        std::env::var("RUBYLIGHT_LINE_MBPS").expect("use an isolated shaped loopback")
    );
    let out = || Output {
        clock: Some(Instant::now()),
        ..Default::default()
    };
    let fixture = Fixture::new();
    let run = start(&fixture, SIZE, out()).await;
    if std::env::var("RUBYLIGHT_LINE_MBPS").as_deref() == Ok("50") {
        run.link.output.high_guess();
    }
    measure("native", run.client.clone(), &run.out).await;
    run.stop().await;
    if std::env::var_os("RUBYLIGHT_NATIVE_ONLY").is_some() {
        return;
    }

    let f = Fixture::new();
    f.client(u32::MAX);
    let (client, http) = https(&f, SIZE).await;
    let screen = out();
    let output = screen.clone();
    let quit = Arc::new(AtomicBool::new(false));
    let stopping = quit.clone();
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let guard = Stop(quit);
    let media = tokio::task::spawn_blocking(move || legacy(output, stopping));
    measure("moonlight+https", client, &screen).await;
    drop(guard);
    media.await.unwrap();
    http.abort();
}

async fn https(f: &Fixture, size: u64) -> (Arc<Client<()>>, tokio::task::JoinHandle<()>) {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let client = crate::tests::bulk::copy::pc(f, addr.port());
    let routes = paired_https::router(f.host.clone(), crate::tests::bulk::copy::generated(size));
    let tls = tls::acceptor(&f.host.identity, true).unwrap();
    let http = tokio::spawn(async move {
        let (stream, peer) = tcp.accept().await.unwrap();
        stream.set_nodelay(true).unwrap();
        let _ = tls::serve_connection(stream, peer, addr, routes, Some(tls)).await;
    });
    (client, http)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "isolated shaped loopback, run alone"]
async fn bulk_idle_rate() {
    const N: u64 = 16 << 20;
    let fixture = Fixture::new();
    fixture.client(u32::MAX);
    let (http, task) = https(&fixture, N).await;
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let router = paired_https::router(fixture.host.clone(), crate::tests::bulk::copy::generated(N));
    let host = crate::listen(fixture.host.clone(), socket, Arc::new(()), router).unwrap();
    let pc = crate::tests::bulk::copy::pc(&fixture, port);
    let pages = nightjar_native::Pages::new();
    pages.open(&pc, nightjar_native::Policy::Required);
    until("paired", WAIT, || pages.connected() == Some(true)).await;
    for (name, client) in [("native", pc), ("https", http)] {
        let start = Instant::now();
        let n = tokio::task::spawn_blocking(move || {
            client.download_file(
                "x",
                N,
                &mut std::io::sink(),
                &mut |_, _| {},
                &TransferCancel::new(),
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(n, N);
        eprintln!(
            "{name} no stream download rate={:.3} Mbit/s",
            n as f64 * 8e-6 / start.elapsed().as_secs_f64()
        );
    }
    drop(pages);
    host.shutdown().await;
    task.abort();
}
