//! Release-only, end-to-end page timings. The capability GET starts a full page refresh in
//! Nightjar. Unlike the five subscriptions, it always requires an answer from the PC.
use super::*;

const SAMPLES: usize = 50;

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "manual release timing on loopback"]
async fn first_answer() {
    assert!(
        !std::hint::black_box(cfg!(debug_assertions)),
        "use --release"
    );
    quiet_page_packets().await;
    for ms in [0, 40] {
        let mut h = Host::new(Duration::from_millis(ms)).await;
        h.start();
        let expected = h.pc.native_capabilities_with_files().unwrap();
        let mut measurements = [[Vec::new(), Vec::new()], [Vec::new(), Vec::new()]];
        for sample in 0..SAMPLES {
            // Alternate which road goes first. Same device, known ports and pin. No previous
            // socket or TLS client state at the start of a cold measurement.
            for native in [sample % 2, 1 - sample % 2] {
                h.pc = HostClient::new("127.0.0.1", h.line.base, common::client_identity())
                    .unwrap()
                    .with_https_port(h.pc.https_port_cached())
                    .with_server_certificate_pem(&h.fixture.host.identity.certificate)
                    .unwrap();
                h.log.take();
                let mut start = Instant::now();
                if native == 1 {
                    h.show();
                    // Include the entire handshake. A call before the page is ready would
                    // measure the immediate HTTPS fallback instead.
                    while host_page::road() != Some("Native") {
                        assert!(start.elapsed() < Duration::from_secs(3));
                        std::thread::sleep(Duration::from_micros(100));
                    }
                }
                for times in &mut measurements[native] {
                    let answer = h.pc.native_capabilities_with_files().unwrap();
                    times.push(start.elapsed());
                    assert!(answer == expected);
                    start = Instant::now();
                }
                host_page::hide();
                let (https, quic) = h.log.take();
                let count = |calls: &[String]| calls.iter().filter(|s| *s == CAPS).count();
                assert_eq!(
                    (count(&https), count(&quic)),
                    ((1 - native) * 2, native * 2)
                );
            }
        }
        let mut blocked = [Vec::new(), Vec::new()];
        h.line.block();
        for _ in 0..SAMPLES {
            h.pc = HostClient::new("127.0.0.1", h.line.base, common::client_identity())
                .unwrap()
                .with_https_port(h.pc.https_port_cached())
                .with_server_certificate_pem(&h.fixture.host.identity.certificate)
                .unwrap();
            h.log.take();
            let mut start = Instant::now();
            h.show();
            for times in &mut blocked {
                let answer = h.pc.native_capabilities_with_files().unwrap();
                times.push(start.elapsed());
                assert!(answer == expected);
                start = Instant::now();
            }
            host_page::hide();
            let (https, native) = h.log.take();
            assert_eq!(https.iter().filter(|s| *s == CAPS).count(), 2);
            assert!(!native.iter().any(|s| s == CAPS));
        }
        for (road, pair) in ["HTTPS", "native", "UDP-blocked"]
            .into_iter()
            .zip(measurements.into_iter().chain([blocked]))
        {
            for (state, mut times) in ["cold", "warm"].into_iter().zip(pair) {
                times.sort_unstable();
                let median = (times[SAMPLES / 2 - 1] + times[SAMPLES / 2]) / 2;
                let maximum = times[SAMPLES - 1];
                println!(
                    "page rtt={ms}ms {road} {state} n={SAMPLES} median={:.3}ms max={:.3}ms",
                    median.as_secs_f64() * 1000.,
                    maximum.as_secs_f64() * 1000.
                );
            }
        }
    }
}

async fn quiet_page_packets() {
    let mut h = Host::new(Duration::ZERO).await;
    h.start();
    h.open();
    std::thread::sleep(Duration::from_millis(750));
    let before = h.line.host_packets();
    std::thread::sleep(Duration::from_secs(6));
    let count = h.line.host_packets() - before;
    println!("quiet page: {count} host UDP packets in 6 seconds");
    assert_eq!(host_page::road(), Some("Native"));
    // Three heartbeats fit in six seconds. A late Windows client ACK can trigger two extra QUIC probes.
    assert!((2..=3).contains(&count));
}
