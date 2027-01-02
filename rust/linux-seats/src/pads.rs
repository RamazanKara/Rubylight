//! Minimal gamepad-only `/dev/uinput` broker over `/run/rubylight/pads.sock` (zero CUSE/FUSE).
//!
//! Hardening (F3 / S2):
//! - Authenticates `SO_PEERCRED` (`uid` + `/proc/<pid>/cgroup` + cached `MainPID`) BEFORE
//!   spawning any thread; unknown callers are dropped immediately with zero fork & zero thread.
//! - Caps total active connections (`16`), connections per seat (`1`), pads per seat (`4`),
//!   and line length (`256` bytes via `BufRead::take(257)`, preventing OOM).

use crate::model::{PolicyError, SeatPaths, validate_seat_id};
use crate::systemd::{chmod, load_ledger, random_hex_32, vouch_pad};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_PADS_PER_SEAT: u8 = 4;
pub const MAX_TOTAL_CONNS: usize = 16;
pub const MAX_LINE_BYTES: usize = 256;
const MAIN_PID_CACHE_TTL: Duration = Duration::from_secs(2);

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
const UI_SET_PHYS: libc::c_ulong = 0x4008_556c;

const GAMEPAD_KEYS: &[(u32, u16)] = &[
    (1 << 0, 0x130),
    (1 << 1, 0x131),
    (1 << 2, 0x133),
    (1 << 3, 0x134),
    (1 << 4, 0x136),
    (1 << 5, 0x137),
    (1 << 6, 0x13a),
    (1 << 7, 0x13b),
    (1 << 8, 0x13c),
    (1 << 9, 0x13d),
    (1 << 10, 0x13e),
];

const GAMEPAD_AXES: &[(u16, i32, i32)] = &[
    (0x00, -32768, 32767),
    (0x01, -32768, 32767),
    (0x02, 0, 255),
    (0x03, -32768, 32767),
    (0x04, -32768, 32767),
    (0x05, 0, 255),
    (0x10, -1, 1),
    (0x11, -1, 1),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PadCommand {
    Create {
        slot: u8,
    },
    Report {
        slot: u8,
        buttons: u32,
        axes: [i32; 8],
    },
    Destroy {
        slot: u8,
    },
}

pub fn parse_pad_command(line: &str) -> Result<PadCommand, PolicyError> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let parse_slot = |s: Option<&&str>| -> Result<u8, PolicyError> {
        let slot: u8 = s
            .ok_or_else(|| PolicyError("missing slot".into()))?
            .parse()
            .map_err(|_| PolicyError("bad slot".into()))?;
        if slot >= MAX_PADS_PER_SEAT {
            return Err(PolicyError(format!("slot {slot} >= {MAX_PADS_PER_SEAT}")));
        }
        Ok(slot)
    };
    match parts.first().copied() {
        Some("CREATE") if parts.len() == 2 => Ok(PadCommand::Create {
            slot: parse_slot(parts.get(1))?,
        }),
        Some("DESTROY") if parts.len() == 2 => Ok(PadCommand::Destroy {
            slot: parse_slot(parts.get(1))?,
        }),
        Some("REPORT") if parts.len() == 11 => {
            let slot = parse_slot(parts.get(1))?;
            let buttons: u32 = parts[2]
                .parse()
                .map_err(|_| PolicyError("bad buttons".into()))?;
            let mut axes = [0i32; 8];
            for (i, tok) in parts[3..11].iter().enumerate() {
                axes[i] = tok.parse().map_err(|_| PolicyError("bad axis".into()))?;
            }
            Ok(PadCommand::Report {
                slot,
                buttons,
                axes,
            })
        }
        _ => Err(PolicyError("invalid pad command".into())),
    }
}

/// Reads one newline-terminated line strictly capped at `max_bytes` (prevents OOM, F3).
pub fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, PolicyError> {
    let mut buf = String::new();
    let n = reader
        .by_ref()
        .take((max_bytes + 1) as u64)
        .read_line(&mut buf)
        .map_err(|e| PolicyError(format!("read pad line: {e}")))?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes || (!buf.ends_with('\n') && buf.len() == max_bytes) {
        return Err(PolicyError("pad command exceeds line limit".into()));
    }
    Ok(Some(buf))
}

/// Tracks active `pads.sock` connections: max `1` per seat UID and `MAX_TOTAL_CONNS` globally (F3).
#[derive(Default)]
pub struct ConnLimiter {
    active_uids: HashSet<u32>,
}

impl ConnLimiter {
    pub fn try_acquire(&mut self, seat_uid: u32) -> Result<(), PolicyError> {
        if self.active_uids.len() >= MAX_TOTAL_CONNS {
            return Err(PolicyError(
                "pads.sock global connection limit reached".into(),
            ));
        }
        if !self.active_uids.insert(seat_uid) {
            return Err(PolicyError(format!(
                "seat uid {seat_uid} already has an active pads.sock connection"
            )));
        }
        Ok(())
    }

    pub fn release(&mut self, seat_uid: u32) {
        self.active_uids.remove(&seat_uid);
    }
}

/// Pure cgroup verification: confirms `pid` lives in `rubylight-seat@<account>.service` (zero fork, F3).
pub fn cgroup_matches_seat(cgroup_text: &str, account: &str) -> bool {
    let want = format!("/rubylight-seat@{account}.service");
    cgroup_text.lines().any(|line| {
        line.rsplit_once(':')
            .map(|(_, path)| path)
            .is_some_and(|p| p == want || p.ends_with(&want))
    })
}

pub fn authorize_pad_peer(
    peer_uid: u32,
    peer_pid: u32,
    seat_uid: Option<u32>,
    seat_main_pid: Option<u32>,
) -> Result<(), PolicyError> {
    if seat_uid != Some(peer_uid) {
        return Err(PolicyError(format!("uid {peer_uid} is not a managed seat")));
    }
    let Some(main_pid) = seat_main_pid.filter(|&p| p > 1) else {
        return Err(PolicyError("seat service has no active MainPID".into()));
    };
    if peer_pid != main_pid {
        return Err(PolicyError(format!(
            "refusing non-host pid {peer_pid} (seat MainPID is {main_pid})"
        )));
    }
    Ok(())
}

pub fn bind_pads_sock(paths: &SeatPaths) -> Result<UnixListener, PolicyError> {
    let sock_path = paths.pads_sock();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
        let _ = chmod(parent, 0o755);
    }
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path)?;
    chmod(&sock_path, 0o666)?;
    Ok(listener)
}

/// Accepts connections, authenticating `SO_PEERCRED` + `/proc/<pid>/cgroup` + cached `MainPID`
/// and enforcing connection caps BEFORE spawning any handler thread (F3).
pub fn accept_pads_loop(paths: &SeatPaths, listener: UnixListener) {
    let limiter = Arc::new(Mutex::new(ConnLimiter::default()));
    let mut main_pid_cache: HashMap<String, (Option<u32>, Instant)> = HashMap::new();

    for stream in listener.incoming().flatten() {
        // 1. Refuse unknown callers BEFORE anything else (zero fork, zero thread).
        let Ok((uid, pid)) = peer_cred(&stream) else {
            continue;
        };
        let Ok(ledger) = load_ledger(paths) else {
            continue;
        };
        let Some(seat) = ledger.seats.into_iter().find(|s| s.uid == Some(uid)) else {
            continue;
        };
        if validate_seat_id(&seat.id).is_err() {
            continue;
        }

        // 2. In-process /proc/<pid>/cgroup check (zero fork).
        let Ok(cg) = fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
            continue;
        };
        if !cgroup_matches_seat(&cg, &seat.account) {
            continue;
        }

        // 3. Cached MainPID lookup (at most once per 2s per seat, never per flood connect).
        let now = Instant::now();
        let main_pid = match main_pid_cache.get(&seat.account) {
            Some(&(cached, ts)) if now.duration_since(ts) < MAIN_PID_CACHE_TTL => cached,
            _ => {
                let fresh = unit_main_pid(&seat.account);
                main_pid_cache.insert(seat.account.clone(), (fresh, now));
                fresh
            }
        };
        if authorize_pad_peer(uid, pid, seat.uid, main_pid).is_err() {
            continue;
        }

        // 4. Enforce global & per-seat connection caps BEFORE spawning thread.
        if limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_acquire(uid)
            .is_err()
        {
            continue;
        }
        let (p, lim) = (paths.clone(), Arc::clone(&limiter));
        std::thread::spawn(move || {
            handle_authenticated_client(&p, &seat.id, &seat.account, stream);
            lim.lock().unwrap_or_else(|e| e.into_inner()).release(uid);
        });
    }
}

#[allow(unsafe_code)]
fn peer_cred(stream: &UnixStream) -> Result<(u32, u32), PolicyError> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: valid unix stream fd and properly sized `ucred`.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    } != 0
    {
        return Err(PolicyError(format!(
            "SO_PEERCRED: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok((cred.uid, cred.pid as u32))
}

fn unit_main_pid(account: &str) -> Option<u32> {
    let out = Command::new("/usr/bin/systemctl")
        .args([
            "show",
            "-p",
            "MainPID",
            "--value",
            &format!("rubylight-seat@{account}.service"),
        ])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u32>()
        .ok()
}

fn handle_authenticated_client(
    paths: &SeatPaths,
    seat_id: &str,
    account: &str,
    stream: UnixStream,
) {
    let mut pads: BTreeMap<u8, LivePad> = BTreeMap::new();
    let mut reader = BufReader::new(stream);
    while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_LINE_BYTES) {
        let Ok(cmd) = parse_pad_command(&line) else {
            continue;
        };
        match cmd {
            PadCommand::Create { slot } => {
                pads.remove(&slot);
                if let Ok(pad) = LivePad::create(paths, seat_id, account, slot) {
                    pads.insert(slot, pad);
                }
            }
            PadCommand::Report {
                slot,
                buttons,
                axes,
            } => {
                if let Some(pad) = pads.get_mut(&slot) {
                    let _ = pad.emit_report(buttons, &axes);
                }
            }
            PadCommand::Destroy { slot } => {
                pads.remove(&slot);
            }
        }
    }
}

struct LivePad {
    file: File,
    vouch_path: PathBuf,
}

#[repr(C)]
struct UinputSetup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    _pad: u16,
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

impl LivePad {
    #[allow(unsafe_code)]
    fn create(
        paths: &SeatPaths,
        seat_id: &str,
        account: &str,
        slot: u8,
    ) -> Result<Self, PolicyError> {
        let nonce = &random_hex_32().map_err(|e| PolicyError(e.to_string()))?[..8];
        let phys = format!("rubylight-seat:{seat_id}:p{slot}-{nonce}");
        let vouch_path = vouch_pad(paths, account, &phys)?;
        let file = OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .map_err(|e| PolicyError(format!("open /dev/uinput: {e}")))?;
        let fd = file.as_raw_fd();
        let cphys = CString::new(phys).map_err(|_| PolicyError("bad phys".into()))?;
        let mut setup = UinputSetup {
            bustype: 0x03,
            vendor: 0x045e,
            product: 0x028e,
            version: 0x0110,
            name: [0; 80],
            ff_effects_max: 0,
        };
        let label = b"Rubylight Seat Controller";
        setup.name[..label.len()].copy_from_slice(label);

        let rc = unsafe {
            let mut ok = libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_KEY)) == 0
                && libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_ABS)) == 0;
            for &(_, key) in GAMEPAD_KEYS {
                ok = ok && libc::ioctl(fd, UI_SET_KEYBIT, libc::c_int::from(key)) == 0;
            }
            for &(abs, min, max) in GAMEPAD_AXES {
                let abs_setup = UinputAbsSetup {
                    code: abs,
                    _pad: 0,
                    value: 0,
                    minimum: min,
                    maximum: max,
                    fuzz: 0,
                    flat: 0,
                    resolution: 0,
                };
                ok = ok
                    && libc::ioctl(fd, UI_SET_ABSBIT, libc::c_int::from(abs)) == 0
                    && libc::ioctl(fd, UI_ABS_SETUP, &raw const abs_setup) == 0;
            }
            ok && libc::ioctl(fd, UI_SET_PHYS, cphys.as_ptr()) == 0
                && libc::ioctl(fd, UI_DEV_SETUP, &raw const setup) == 0
                && libc::ioctl(fd, UI_DEV_CREATE) == 0
        };
        if !rc {
            let _ = fs::remove_file(&vouch_path);
            return Err(PolicyError(format!(
                "uinput create failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self { file, vouch_path })
    }

    fn emit_report(&mut self, buttons: u32, axes: &[i32; 8]) -> std::io::Result<()> {
        let mut buf = Vec::with_capacity(24 * (GAMEPAD_KEYS.len() + GAMEPAD_AXES.len() + 1));
        for &(mask, code) in GAMEPAD_KEYS {
            push_ev(&mut buf, EV_KEY, code, i32::from(buttons & mask != 0));
        }
        for (&(code, _, _), &val) in GAMEPAD_AXES.iter().zip(axes.iter()) {
            push_ev(&mut buf, EV_ABS, code, val);
        }
        push_ev(&mut buf, EV_SYN, 0, 0);
        self.file.write_all(&buf)
    }
}

impl Drop for LivePad {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
        let _ = fs::remove_file(&self.vouch_path);
    }
}

fn push_ev(buf: &mut Vec<u8>, kind: u16, code: u16, value: i32) {
    buf.extend_from_slice(&[0u8; 16]);
    buf.extend_from_slice(&kind.to_ne_bytes());
    buf.extend_from_slice(&code.to_ne_bytes());
    buf.extend_from_slice(&value.to_ne_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_line_reader_and_conn_limiter_and_cgroup_guard_f3() {
        // Oversized line without newline rejected immediately without buffering whole payload (F3).
        let huge = vec![b'A'; 100_000];
        let mut cur = BufReader::new(&huge[..]);
        assert!(read_bounded_line(&mut cur, MAX_LINE_BYTES).is_err());

        let ok_in = b"CREATE 0\n";
        let mut cur_ok = BufReader::new(&ok_in[..]);
        assert_eq!(
            read_bounded_line(&mut cur_ok, MAX_LINE_BYTES)
                .unwrap()
                .as_deref(),
            Some("CREATE 0\n")
        );

        // Per-seat (1) and global (16) connection caps enforced (F3).
        let mut lim = ConnLimiter::default();
        assert!(lim.try_acquire(966).is_ok());
        assert!(
            lim.try_acquire(966).is_err(),
            "duplicate seat connection must be rejected"
        );
        for uid in 967..(966 + MAX_TOTAL_CONNS as u32) {
            assert!(lim.try_acquire(uid).is_ok());
        }
        assert!(
            lim.try_acquire(2000).is_err(),
            "global cap must reject 17th connection"
        );
        lim.release(966);
        assert!(lim.try_acquire(966).is_ok());

        // Cgroup check matches exact seat unit only (zero fork, F3).
        assert!(cgroup_matches_seat(
            "0::/user.slice/user-966.slice/rubylight-seat@rl-seat-1.service\n",
            "rl-seat-1"
        ));
        assert!(!cgroup_matches_seat(
            "0::/user.slice/user-966.slice/rubylight-seat@rl-seat-2.service\n",
            "rl-seat-1"
        ));
        assert!(!cgroup_matches_seat(
            "0::/user.slice/user-1000.slice/session-1.scope\n",
            "rl-seat-1"
        ));

        // Peer auth & uinput struct UAPI sizes.
        assert!(authorize_pad_peer(966, 4200, Some(966), Some(4200)).is_ok());
        assert!(authorize_pad_peer(966, 4299, Some(966), Some(4200)).is_err());
        assert_eq!(std::mem::size_of::<UinputSetup>(), 92);
        assert_eq!(std::mem::size_of::<UinputAbsSetup>(), 28);
        assert!(parse_pad_command("CREATE 4").is_err() && parse_pad_command("KEY 30 1").is_err());
    }
}
