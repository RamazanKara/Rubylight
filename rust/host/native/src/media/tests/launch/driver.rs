//! Sealed input through the real endpoint hook, inbox and control pass.
//! Keep transport scheduling outside the CPU interval. The paired socket
//! timing in timing/input.rs measures socket and codec costs separately.
use super::*;
use crate::media::tests::timing::Cost;
use nightjar_engine::input::InputEvent;
use nightjar_native::input::Sender;
use rubylight_native::{
    Packets,
    wire::{ALPN, datagram as dg, sort::Packet},
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    input::Input,
    native_media::{Handshake, Zeroizing, connection},
};
use std::time::Instant;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "optimized, paced Linux endpoint timing"]
async fn native_input_driver_timing() {
    let f = Fixture::new();
    let _client = f.client(u32::MAX);
    let recorder = Arc::new(reconnect_harness::Fixture {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    });
    f.host.set_reconnect_fixture(recorder.clone());
    let (app, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();
    let mut peer = Peer::new(&f, address).await;
    peer.change(method::LAUNCH, 1, launch(app.id())).await;
    peer.ready(1, true, false).await;
    let suite = MediaSuite::from_cipher_mask_bit(peer.greeting.cipher).unwrap();
    let context = Handshake {
        alpn: ALPN,
        client_leaf: &f.host.identity.der,
        host_leaf: &peer.conn.peer_certificate().unwrap(),
        resumed: false,
        admitted: true,
        suite,
        nonce: &peer.greeting.nonce,
    }
    .exporter_context()
    .unwrap();
    let mut secret = Zeroizing::new([0; 32]);
    peer.conn.export_media(&context, &mut secret).unwrap();
    let (seal, _) = connection(secret, suite, StreamRole::Client, address);
    let hub = listener.service.hub.as_ref().unwrap();
    let link = hub
        .routes
        .read()
        .unwrap()
        .peers
        .values()
        .find_map(|l| l.upgrade())
        .unwrap();
    let mut poll = listener
        .service
        .pipeline
        .as_ref()
        .unwrap()
        .recorded_input(&f.host);
    let mut sender = Sender::new(1, 1);
    let mut bytes = Vec::with_capacity(dg::FIRST_DATAGRAM);
    let mut seq = 0;
    let mut run = |held: bool| {
        const N: usize = 1000;
        let mut elapsed = Vec::with_capacity(N);
        let mut cost = Cost::default();
        let mut origin = Instant::now();
        for i in 0..N + 50 {
            if i == 50 {
                cost = Cost::default();
                origin = Instant::now();
            }
            if i >= 50 {
                std::thread::sleep(
                    (origin + Duration::from_millis((i - 50) as u64))
                        .saturating_duration_since(Instant::now()),
                );
            }
            seq += 1;
            let start = Instant::now();
            let e = InputEvent::MouseMove { dx: 1, dy: -1 };
            sender.event(&e, e.default_delivery());
            bytes.clear();
            bytes.resize(dg::HEADER_BYTES, 0);
            assert!(sender.log.write(seq, &mut bytes));
            bytes.resize(bytes.len() + dg::TAG_BYTES, 0);
            seal.seal(&mut bytes).unwrap();
            cost.measure(|| hub.receive(link.output.peer(), Packet::Ours, &mut bytes));
            loop {
                poll();
                if let Some(Input::Relative { .. }) =
                    recorder.forwarded_inputs.lock().unwrap().pop()
                {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_millis(150),
                    "input blocked"
                );
                std::thread::yield_now();
            }
            if i >= 50 {
                elapsed.push(start.elapsed().as_nanos());
            }
            sender.log.confirmed(seq, 1, seq as u32, &mut sender.text);
        }
        elapsed.sort_unstable();
        println!(
            "endpoint held={held} moves={N} median_ns={} p99_ns={} driver_cpu_ns={} driver_allocations={}",
            elapsed[N / 2],
            elapsed[N * 99 / 100],
            cost.time / N as u64,
            cost.allocations
        );
        assert_eq!(cost.allocations, 0);
    };
    run(false);
    link.output.with_picture_turn(|| run(true));
    drop(poll);
    peer.conn.close(stream::close::DONE);
    listener.shutdown().await;
}
