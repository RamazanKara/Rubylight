//! Ephemeral container probe binary used by `tests/container_smoke.sh` to verify
//! real kernel enforcement of D1 (RO mount), D2 (slice/home), D3 (eBPF loopback/IPv6),
//! and D4 (/tmp and /dev/shm isolation) inside a throw-away systemd container.

#![deny(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("listen") => {
            // Usage: seat_probe listen <addr:port> <banner>
            let addr = &args[1];
            let banner = args[2].as_bytes().to_vec();
            let listener = TcpListener::bind(addr).expect("listen bind failed");
            println!("BOUND {}", listener.local_addr().unwrap());
            for mut s in listener.incoming().flatten() {
                let _ = s.write_all(&banner);
            }
        }
        Some("check-bind") => {
            // Usage: seat_probe check-bind <addr:port> <expect: allow|deny|rewrite:ip>
            let addr = &args[1];
            let expect = &args[2];
            match TcpListener::bind(addr) {
                Ok(l) => {
                    let local = l.local_addr().unwrap();
                    if expect == "allow" {
                        println!("PASS bind {addr} -> {local}");
                    } else if let Some(want_ip) = expect.strip_prefix("rewrite:") {
                        assert_eq!(
                            local.ip().to_string(),
                            want_ip,
                            "expected rewrite to {want_ip}, got {local}"
                        );
                        println!("PASS bind {addr} rewritten -> {local}");
                    } else {
                        panic!("FAIL bind {addr} unexpectedly succeeded ({local}), expected {expect}");
                    }
                }
                Err(e) => {
                    if expect == "deny" {
                        assert_eq!(
                            e.kind(),
                            ErrorKind::PermissionDenied,
                            "expected EPERM on bind {addr}, got {e}"
                        );
                        println!("PASS bind {addr} denied ({e})");
                    } else {
                        panic!("FAIL bind {addr} failed ({e}), expected {expect}");
                    }
                }
            }
        }
        Some("check-connect") => {
            // Usage: seat_probe check-connect <addr:port> <expect: deny|banner:TEXT>
            let addr: SocketAddr = args[1].parse().expect("bad socket addr");
            let expect = &args[2];
            match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
                Ok(mut s) => {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = String::new();
                    let _ = s.read_to_string(&mut buf);
                    if let Some(want) = expect.strip_prefix("banner:") {
                        assert_eq!(buf.trim(), want, "wrong banner from {addr}: '{buf}'");
                        println!("PASS connect {addr} -> banner '{want}'");
                    } else {
                        panic!("FAIL connect {addr} unexpectedly succeeded (banner='{buf}'), expected {expect}");
                    }
                }
                Err(e) => {
                    if expect == "deny" {
                        assert!(
                            matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ConnectionRefused),
                            "expected EPERM on connect {addr}, got {e}"
                        );
                        println!("PASS connect {addr} blocked ({e})");
                    } else {
                        panic!("FAIL connect {addr} failed ({e}), expected {expect}");
                    }
                }
            }
        }
        Some("check-ro") => {
            // Usage: seat_probe check-ro <file_to_read> <path_to_try_write>
            let content = std::fs::read_to_string(&args[1]).expect("read from RO lib failed");
            assert!(!content.is_empty());
            let err = std::fs::write(&args[2], b"trojan").expect_err("write to RO lib must fail");
            assert!(
                err.raw_os_error() == Some(libc::EROFS) || err.kind() == ErrorKind::PermissionDenied,
                "expected EROFS/EACCES, got {err}"
            );
            println!("PASS ro-lib read ok, write blocked ({err})");
        }
        Some("check-hidden") => {
            // Usage: seat_probe check-hidden <path>
            let p = Path::new(&args[1]);
            if p.exists() {
                panic!("FAIL secret path {} is visible!", p.display());
            }
            println!("PASS hidden {}", p.display());
        }
        other => panic!("unknown mode {other:?}"),
    }
}
