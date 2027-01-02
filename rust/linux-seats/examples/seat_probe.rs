//! Ephemeral container probe binary for `tests/container_smoke.sh`: TCP/abstract-socket
//! isolation checks, RO mount checks, and a 150 Mbit/s UDP direct-vs-forwarded benchmark (S1).

#![deny(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr as UnixAddr, UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

#[allow(unsafe_code)]
fn configure_udp_rcvbuf(sock: &UdpSocket, req_bytes: Option<i32>) -> i32 {
    let fd = sock.as_raw_fd();
    if let Some(sz) = req_bytes {
        // SAFETY: valid socket fd and integer pointer/length for SO_RCVBUF.
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                (&raw const sz).cast(),
                std::mem::size_of::<i32>() as libc::socklen_t,
            );
        }
    }
    let mut actual: i32 = 0;
    let mut len = std::mem::size_of::<i32>() as libc::socklen_t;
    // SAFETY: valid socket fd and output buffer for getsockopt(SO_RCVBUF).
    unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&raw mut actual).cast(),
            &raw mut len,
        );
    }
    actual
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("listen") => {
            let l = TcpListener::bind(&args[1]).expect("listen bind failed");
            println!("BOUND {}", l.local_addr().unwrap());
            for mut s in l.incoming().flatten() {
                let _ = s.write_all(args[2].as_bytes());
            }
        }
        Some("check-connect") => {
            let addr: SocketAddr = args[1].parse().expect("bad addr");
            let expect = &args[2];
            match TcpStream::connect_timeout(&addr, Duration::from_millis(800)) {
                Ok(mut s) => {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
                    let mut buf = String::new();
                    let _ = s.read_to_string(&mut buf);
                    if let Some(want) = expect.strip_prefix("banner:") {
                        assert_eq!(buf.trim(), want, "wrong banner from {addr}: '{buf}'");
                        println!("PASS connect {addr} -> '{want}'");
                    } else {
                        panic!("FAIL connect {addr} succeeded (banner='{buf}'), expected {expect}");
                    }
                }
                Err(e) => {
                    assert_eq!(
                        expect, "deny",
                        "connect {addr} failed ({e}), expected {expect}"
                    );
                    println!("PASS connect {addr} blocked ({e})");
                }
            }
        }
        Some("abstract-listen") => {
            let addr = UnixAddr::from_abstract_name(args[1].as_bytes()).unwrap();
            let l = UnixListener::bind_addr(&addr).expect("abstract bind failed");
            println!("BOUND @{}", args[1]);
            for mut s in l.incoming().flatten() {
                let _ = s.write_all(b"OWNER_ABSTRACT");
            }
        }
        Some("abstract-connect") => {
            let addr = UnixAddr::from_abstract_name(args[1].as_bytes()).unwrap();
            match UnixStream::connect_addr(&addr) {
                Ok(_) => panic!("FAIL abstract socket @{} was reachable from seat!", args[1]),
                Err(e) => println!("PASS abstract @{} blocked ({e})", args[1]),
            }
        }
        Some("check-ro") => {
            assert!(
                !std::fs::read_to_string(&args[1])
                    .expect("read RO failed")
                    .is_empty()
            );
            let err = std::fs::write(&args[2], b"trojan").expect_err("RO write must fail");
            assert!(
                err.raw_os_error() == Some(libc::EROFS)
                    || err.kind() == ErrorKind::PermissionDenied,
                "expected EROFS/EACCES, got {err}"
            );
            println!("PASS ro check {} (write -> {err})", args[1]);
        }
        Some("check-hidden") => {
            assert!(
                !Path::new(&args[1]).exists(),
                "FAIL {} is visible!",
                args[1]
            );
            println!("PASS hidden {}", args[1]);
        }
        Some("udp-bench-recv") => {
            // Usage: seat_probe udp-bench-recv <bind_addr> <out_file> [rcvbuf_bytes]
            let sock = UdpSocket::bind(&args[1]).expect("udp bind");
            let req_buf = args.get(3).and_then(|s| s.parse::<i32>().ok());
            let actual_rcvbuf = configure_udp_rcvbuf(&sock, req_buf);
            sock.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut buf = [0u8; 2048];
            let mut received = 0u64;
            let mut bytes = 0u64;
            let mut max_seq = 0u64;
            let mut prev_transit_ns: Option<i64> = None;
            let mut jitters_us: Vec<u64> = Vec::with_capacity(100_000);
            let mut start: Option<Instant> = None;
            let origin = Instant::now();
            while let Ok((n, _)) = sock.recv_from(&mut buf) {
                if n == 4 && &buf[..4] == b"DONE" {
                    break;
                }
                if n < 16 {
                    continue;
                }
                let now = Instant::now();
                let t0 = *start.get_or_insert(now);
                let seq = u64::from_le_bytes(buf[0..8].try_into().unwrap());
                let send_ns = u64::from_le_bytes(buf[8..16].try_into().unwrap()) as i64;
                let recv_ns = now.duration_since(origin).as_nanos() as i64;
                let transit = recv_ns - send_ns;
                if let Some(prev) = prev_transit_ns {
                    jitters_us.push(((transit - prev).unsigned_abs()) / 1000);
                }
                prev_transit_ns = Some(transit);
                received += 1;
                bytes += n as u64;
                max_seq = max_seq.max(seq + 1);
                let _ = t0;
            }
            let elapsed = start
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(1.0)
                .max(0.001);
            let mbps = (bytes as f64 * 8.0) / (elapsed * 1_000_000.0);
            let loss_pct = if max_seq > 0 {
                (max_seq.saturating_sub(received) as f64) * 100.0 / (max_seq as f64)
            } else {
                0.0
            };
            jitters_us.sort_unstable();
            let p50 = jitters_us.get(jitters_us.len() / 2).copied().unwrap_or(0);
            let p99 = jitters_us
                .get((jitters_us.len() * 99) / 100)
                .copied()
                .unwrap_or(0);
            let line = format!(
                "rx={received}/{max_seq} mbps={mbps:.1} loss={loss_pct:.3}% rcvbuf={actual_rcvbuf} jitter_p50={p50}us jitter_p99={p99}us\n"
            );
            std::fs::write(&args[2], &line).unwrap();
            print!("{line}");
        }
        Some("udp-bench-send") => {
            // Usage: seat_probe udp-bench-send <dst_addr> <mbps> <secs>
            let dst: SocketAddr = args[1].parse().expect("bad dst");
            let mbps: f64 = args[2].parse().expect("bad mbps");
            let secs: u64 = args[3].parse().expect("bad secs");
            let sock = UdpSocket::bind("0.0.0.0:0").unwrap();
            run_udp_sender(&sock, dst, mbps, secs);
        }
        Some("udp-bench-stream-srv") => {
            // Wait for 1 trigger packet from client, then blast UDP stream back to peer (Moonlight dir).
            // Usage: seat_probe udp-bench-stream-srv <bind_addr> <mbps> <secs>
            let sock = UdpSocket::bind(&args[1]).expect("udp bind");
            let mbps: f64 = args[2].parse().expect("bad mbps");
            let secs: u64 = args[3].parse().expect("bad secs");
            let mut trig = [0u8; 64];
            let (_, peer) = sock.recv_from(&mut trig).expect("recv trigger");
            run_udp_sender(&sock, peer, mbps, secs);
        }
        Some("udp-bench-stream-cli") => {
            // Send trigger packet to server, then receive 150 Mbit/s stream reply.
            // Usage: seat_probe udp-bench-stream-cli <srv_addr> <out_file> [rcvbuf_bytes]
            let srv: SocketAddr = args[1].parse().expect("bad srv");
            let sock = UdpSocket::bind("0.0.0.0:0").expect("udp bind");
            let req_buf = args.get(3).and_then(|s| s.parse::<i32>().ok());
            let actual_rcvbuf = configure_udp_rcvbuf(&sock, req_buf);
            sock.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            sock.send_to(b"PING", srv).expect("send trigger");
            run_udp_receiver(&sock, actual_rcvbuf, &args[2]);
        }
        other => panic!("unknown mode {other:?}"),
    }
}

fn run_udp_sender(sock: &UdpSocket, dst: SocketAddr, mbps: f64, secs: u64) {
    let pkt_bytes = 1200usize;
    let pps = (mbps * 1_000_000.0) / (pkt_bytes as f64 * 8.0);
    let ns_per_pkt = (1_000_000_000.0 / pps) as u64;
    let mut buf = [0u8; 1200];
    let start = Instant::now();
    let end = Duration::from_secs(secs);
    let mut seq = 0u64;
    while start.elapsed() < end {
        let target_ns = seq * ns_per_pkt;
        while (start.elapsed().as_nanos() as u64) < target_ns {
            std::hint::spin_loop();
        }
        let now_ns = start.elapsed().as_nanos() as u64;
        buf[0..8].copy_from_slice(&seq.to_le_bytes());
        buf[8..16].copy_from_slice(&now_ns.to_le_bytes());
        let _ = sock.send_to(&buf, dst);
        seq += 1;
    }
    for _ in 0..5 {
        let _ = sock.send_to(b"DONE", dst);
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("sent={seq} target_mbps={mbps} secs={secs}");
}

fn run_udp_receiver(sock: &UdpSocket, actual_rcvbuf: i32, out_file: &str) {
    let mut buf = [0u8; 2048];
    let mut received = 0u64;
    let mut bytes = 0u64;
    let mut max_seq = 0u64;
    let mut prev_transit_ns: Option<i64> = None;
    let mut jitters_us: Vec<u64> = Vec::with_capacity(100_000);
    let mut start: Option<Instant> = None;
    let origin = Instant::now();
    while let Ok((n, _)) = sock.recv_from(&mut buf) {
        if n == 4 && &buf[..4] == b"DONE" {
            break;
        }
        if n < 16 {
            continue;
        }
        let now = Instant::now();
        let _ = start.get_or_insert(now);
        let seq = u64::from_le_bytes(buf[0..8].try_into().unwrap());
        let send_ns = u64::from_le_bytes(buf[8..16].try_into().unwrap()) as i64;
        let recv_ns = now.duration_since(origin).as_nanos() as i64;
        let transit = recv_ns - send_ns;
        if let Some(prev) = prev_transit_ns {
            jitters_us.push(((transit - prev).unsigned_abs()) / 1000);
        }
        prev_transit_ns = Some(transit);
        received += 1;
        bytes += n as u64;
        max_seq = max_seq.max(seq + 1);
    }
    let elapsed = start
        .map(|t| t.elapsed().as_secs_f64())
        .unwrap_or(1.0)
        .max(0.001);
    let mbps = (bytes as f64 * 8.0) / (elapsed * 1_000_000.0);
    let loss_pct = if max_seq > 0 {
        (max_seq.saturating_sub(received) as f64) * 100.0 / (max_seq as f64)
    } else {
        0.0
    };
    jitters_us.sort_unstable();
    let p50 = jitters_us.get(jitters_us.len() / 2).copied().unwrap_or(0);
    let p99 = jitters_us
        .get((jitters_us.len() * 99) / 100)
        .copied()
        .unwrap_or(0);
    let line = format!(
        "rx={received}/{max_seq} mbps={mbps:.1} loss={loss_pct:.3}% rcvbuf={actual_rcvbuf} jitter_p50={p50}us jitter_p99={p99}us\n"
    );
    std::fs::write(out_file, &line).unwrap();
    print!("{line}");
}
