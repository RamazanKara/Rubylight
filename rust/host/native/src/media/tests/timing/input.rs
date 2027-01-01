//! Identical paced motion through the two send logs, authenticated
//! loopback and the last semantic handoff before the OS injector. The
//! confirmation is immediate on both sides; no ACK cost or scheduler wait.
use super::{Cost, Duration, Instant, MediaSuite, StreamRole, Zeroizing, connection, dg, socket};
use crate::media::session::input_tests::Recorder;
use butterpollo_session::direct_input::{DirectInputKeys, DirectInputTable, seal_into};
use nightjar_engine::input::InputEvent;
use nightjar_native::input::Sender;
use rubylight_native::wire::input::InputReceiver;
use rubylight_protocol::{direct_input as direct, input_repeat as repeat};
use rubylight_wire::input::{self, Input};

#[test]
#[ignore = "optimized, paced Linux loopback"]
fn native_input_timing() {
    for native in [false, true, true, false] {
        measure(native)
    }
}

fn measure(native: bool) {
    const WARM: u32 = 100;
    const N: u32 = 2000;
    let (client, host) = (socket(), socket());
    let from = client.local_addr().unwrap();
    let to = host.local_addr().unwrap();
    let mut legacy = repeat::Sender::default();
    let mut received = repeat::Receiver::default();
    let direct = DirectInputKeys::derive(&[42; 16]);
    let mut peers = DirectInputTable::default();
    peers.insert(1u8, &[42; 16], from);
    let mut packet = [0; direct::MAX_DATAGRAM_BYTES];
    let mut plain = [0; direct::MAX_PAYLOAD_BYTES];
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let keys = |role, peer| connection(Zeroizing::new([47; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (seal, _) = keys(StreamRole::Client, to);
    let (_, mut open) = keys(StreamRole::Host, from);
    let mut recorder = Recorder::default();
    let mut scratch = [0; dg::FIRST_DATAGRAM];
    let mut wire = Vec::with_capacity(dg::FIRST_DATAGRAM);
    let mut costs = [Cost::default(), Cost::default()];
    let mut times = Vec::with_capacity(N as usize);
    let mut start = Instant::now();
    for seq in 1..=WARM + N {
        if seq == WARM + 1 {
            start = Instant::now();
            costs = [Cost::default(), Cost::default()];
        }
        if seq > WARM {
            let due = start + Duration::from_millis((seq - WARM - 1).into());
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let pressed = Instant::now();
        costs[0].measure(|| {
            wire.clear();
            if native {
                let e = InputEvent::MouseMove { dx: 1, dy: -1 };
                sender.event(&e, e.default_delivery());
                wire.resize(dg::HEADER_BYTES, 0);
                assert!(sender.log.write(seq.into(), &mut wire));
                wire.resize(wire.len() + dg::TAG_BYTES, 0);
                let (_, peer) = seal.seal(&mut wire).unwrap();
                client.send_to(&wire, peer).unwrap();
            } else {
                legacy.motion(1, -1);
                assert!(legacy.write(seq, &mut wire));
                let header = direct::Header {
                    flags: direct::FLAG_REPEAT,
                    session_tag: direct.session_tag,
                    seq,
                };
                let n = seal_into(&direct.key, header, &wire, &mut packet).unwrap();
                client.send_to(&packet[..n], to).unwrap();
            }
        });
        costs[1].measure(|| {
            let n = host.recv(&mut scratch).unwrap();
            if native {
                let part = open.open(&mut scratch[..n]).unwrap().part;
                recorder.native(&mut rx, part);
            } else {
                let (_, len) = peers.open_into(from, &scratch[..n], &mut plain).unwrap();
                received
                    .datagram(seq, &plain[..len], |p| {
                        recorder.classic(input::decode(p).unwrap())
                    })
                    .unwrap();
            }
        });
        if seq > WARM {
            times.push(pressed.elapsed().as_nanos() as u64);
        }
        assert!(matches!(recorder.take(), Input::Relative { x: 1, y: -1 }));
        if native {
            let (round, n) = rx.applied();
            sender.log.confirmed(seq.into(), round, n, &mut sender.text);
        } else {
            legacy.confirmed(received.confirmed());
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let pending = if native {
        sender.log.repeat_after_ms()
    } else {
        legacy.repeat_after_ms()
    };
    assert!(pending.is_none());
    wire.clear();
    assert!(
        !(if native {
            sender.log.write(5000, &mut wire)
        } else {
            legacy.write(N + WARM + 1, &mut wire)
        })
    );
    times.sort_unstable();
    println!(
        "{} moves={} median_ns={} p99_ns={} cpu_send_ns={} cpu_receive_ns={} input_pps={:.1} idle_input_pps=0 alloc_send={} alloc_receive={}",
        if native { "native" } else { "moonlight" },
        N,
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        costs[0].time / u64::from(N),
        costs[1].time / u64::from(N),
        N as f64 / elapsed,
        costs[0].allocations,
        costs[1].allocations
    );
    assert_eq!(costs[0].allocations + costs[1].allocations, 0);
}
