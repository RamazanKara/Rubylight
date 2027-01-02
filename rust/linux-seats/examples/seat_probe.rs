//! Ephemeral container probe binary for `tests/container_smoke.sh`: TCP/abstract-socket
//! isolation checks and RO mount checks.

#![deny(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr as UnixAddr, UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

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
        Some("pads-reject-check") => {
            let mut s = UnixStream::connect(&args[1]).expect("connect pads.sock");
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = s.write_all(b"CREATE 0\n");
            let mut b = [0u8; 16];
            match s.read(&mut b) {
                Ok(0) => println!("PASS pads.sock closed unauthorized caller immediately"),
                Err(e)
                    if e.kind() == ErrorKind::ConnectionReset
                        || e.kind() == ErrorKind::BrokenPipe =>
                {
                    println!("PASS pads.sock reset unauthorized caller ({e})");
                }
                other => panic!("FAIL pads.sock kept unauthorized caller open: {other:?}"),
            }
        }
        other => panic!("unknown mode {other:?}"),
    }
}
