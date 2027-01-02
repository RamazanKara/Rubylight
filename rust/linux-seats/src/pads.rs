//! Minimal gamepad-only `/dev/uinput` broker over `/run/rubylight/pads.sock` (zero CUSE / FUSE).
//!
//! Why a tiny broker instead of direct `/dev/uinput` access:
//! - Giving seat users direct `/dev/uinput` access would let any game inject keyboard/mouse events
//!   into the owner's desktop (`seat0`).
//! - Instead, `rubylight-seats serve` opens `/dev/uinput` as root, authenticates each client via
//!   kernel `SO_PEERCRED` (`uid == rl-seat-N` AND `pid == MainPID` of `rubylight-seat@rl-seat-N`,
//!   so same-UID games in that seat are rejected without needing any env token), and exposes ONLY
//!   hardcoded gamepad buttons (`BTN_SOUTH..BTN_THUMBR`) and axes (`ABS_X..HAT0Y`).
//! - Before `UI_DEV_CREATE`, the broker stamps `phys = "rubylight-seat:<seat_id>:<slot>-<rand>"`
//!   and vouches it so `65-rubylight-seats.rules` + `systemd-udevd` assigns `0600 rl-seat-N:root`
//!   (`ID_SEAT=seat-rl-seat-N`). Pads and vouch files are torn down automatically on disconnect.

use crate::cleanup::SeatPaths;
use crate::model::{PolicyError, validate_seat_id};
use crate::systemd::{load_ledger, random_hex_32, vouch_pad};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;

pub const MAX_PADS_PER_SEAT: u8 = 4;

// Linux x86_64/arm64 uinput ioctl numbers (gamepad-only subset; NEVER keyboard/mouse).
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

/// Hardcoded Xbox-layout gamepad buttons (never keyboard/mouse keys).
const GAMEPAD_KEYS: &[(u32, u16)] = &[
    (1 << 0, 0x130),  // BTN_SOUTH
    (1 << 1, 0x131),  // BTN_EAST
    (1 << 2, 0x133),  // BTN_WEST
    (1 << 3, 0x134),  // BTN_NORTH
    (1 << 4, 0x136),  // BTN_TL
    (1 << 5, 0x137),  // BTN_TR
    (1 << 6, 0x13a),  // BTN_SELECT
    (1 << 7, 0x13b),  // BTN_START
    (1 << 8, 0x13c),  // BTN_MODE
    (1 << 9, 0x13d),  // BTN_THUMBL
    (1 << 10, 0x13e), // BTN_THUMBR
];

const GAMEPAD_AXES: &[(u16, i32, i32)] = &[
    (0x00, -32768, 32767), // ABS_X
    (0x01, -32768, 32767), // ABS_Y
    (0x02, 0, 255),        // ABS_Z (LT)
    (0x03, -32768, 32767), // ABS_RX
    (0x04, -32768, 32767), // ABS_RY
    (0x05, 0, 255),        // ABS_RZ (RT)
    (0x10, -1, 1),         // ABS_HAT0X
    (0x11, -1, 1),         // ABS_HAT0Y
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

/// Parses one text protocol command from a seat's `butterpollo` over `pads.sock`.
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

/// Pure peer-credential authorization policy: rejects any peer whose UID is not a managed seat
/// OR whose PID is not that seat unit's `MainPID` (blocks same-UID games in the seat, S2).
pub fn authorize_pad_peer(
    peer_uid: u32,
    peer_pid: u32,
    seat_uid: Option<u32>,
    seat_main_pid: Option<u32>,
) -> Result<(), PolicyError> {
    let Some(expected_uid) = seat_uid else {
        return Err(PolicyError(format!("uid {peer_uid} is not a managed seat")));
    };
    if peer_uid != expected_uid {
        return Err(PolicyError("seat uid mismatch".into()));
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

/// Binds `/run/rubylight/pads.sock` (call before `sd_notify("READY=1")` so seats never race).
pub fn bind_pads_sock(paths: &SeatPaths) -> Result<UnixListener, PolicyError> {
    let sock_path = paths.pads_sock();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent).map_err(|e| PolicyError(e.to_string()))?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o755));
    }
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| PolicyError(format!("bind {}: {e}", sock_path.display())))?;
    // Seat users connect and are authenticated strictly by kernel SO_PEERCRED (uid + MainPID).
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o666))
        .map_err(|e| PolicyError(e.to_string()))?;
    Ok(listener)
}

/// Accepts connections on an already-bound `/run/rubylight/pads.sock` until the process exits.
pub fn accept_pads_loop(paths: &SeatPaths, listener: UnixListener) {
    for stream in listener.incoming().flatten() {
        let p = paths.clone();
        std::thread::spawn(move || {
            let _ = handle_client(&p, stream);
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
    // SAFETY: valid unix stream fd and properly sized `ucred` output buffer.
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
            "SO_PEERCRED failed: {}",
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

fn handle_client(paths: &SeatPaths, stream: UnixStream) -> Result<(), PolicyError> {
    let (uid, pid) = peer_cred(&stream)?;
    let ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.uid == Some(uid))
        .ok_or_else(|| PolicyError(format!("unknown seat uid {uid}")))?;
    validate_seat_id(&seat.id)?;
    authorize_pad_peer(uid, pid, seat.uid, unit_main_pid(&seat.account))?;

    let mut pads: BTreeMap<u8, LivePad> = BTreeMap::new();
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.len() > 256 {
            break;
        }
        let Ok(cmd) = parse_pad_command(&line) else {
            continue;
        };
        match cmd {
            PadCommand::Create { slot } => {
                pads.remove(&slot);
                if let Ok(pad) = LivePad::create(paths, &seat.id, &seat.account, slot) {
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
    // Dropping `pads` destroys all kernel uinput devices and removes their vouch files.
    Ok(())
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
            bustype: 0x03, // BUS_USB
            vendor: 0x045e,
            product: 0x028e,
            version: 0x0110,
            name: [0; 80],
            ff_effects_max: 0,
        };
        let label = b"Rubylight Seat Controller";
        setup.name[..label.len()].copy_from_slice(label);

        // SAFETY: `fd` is a valid `/dev/uinput` descriptor; ioctl structs match Linux UAPI.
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
            ok = ok
                && libc::ioctl(fd, UI_SET_PHYS, cphys.as_ptr()) == 0
                && libc::ioctl(fd, UI_DEV_SETUP, &raw const setup) == 0
                && libc::ioctl(fd, UI_DEV_CREATE) == 0;
            ok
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
        // SAFETY: valid `/dev/uinput` descriptor; best-effort destroy before close.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
        let _ = fs::remove_file(&self.vouch_path);
    }
}

fn push_ev(buf: &mut Vec<u8>, kind: u16, code: u16, value: i32) {
    // struct input_event on 64-bit Linux: timeval (16 B) + type (2) + code (2) + value (4).
    buf.extend_from_slice(&[0u8; 16]);
    buf.extend_from_slice(&kind.to_ne_bytes());
    buf.extend_from_slice(&code.to_ne_bytes());
    buf.extend_from_slice(&value.to_ne_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_peer_auth_rejects_same_uid_game_and_non_seats_s2() {
        // Only the seat's MainPID (butterpollo --seat-contract) is accepted.
        assert!(authorize_pad_peer(966, 4200, Some(966), Some(4200)).is_ok());
        // Same-UID game child process inside the seat is rejected!
        assert!(authorize_pad_peer(966, 4299, Some(966), Some(4200)).is_err());
        // Owner or unrelated UID rejected.
        assert!(authorize_pad_peer(1000, 4200, None, Some(4200)).is_err());
        assert!(authorize_pad_peer(967, 4200, Some(966), Some(4200)).is_err());
    }

    #[test]
    fn pad_command_parser_enforces_bounds_and_gamepad_only_protocol() {
        assert_eq!(std::mem::size_of::<UinputSetup>(), 92);
        assert_eq!(std::mem::size_of::<UinputAbsSetup>(), 28);
        assert_eq!(
            parse_pad_command("CREATE 0").unwrap(),
            PadCommand::Create { slot: 0 }
        );
        assert_eq!(
            parse_pad_command("DESTROY 3").unwrap(),
            PadCommand::Destroy { slot: 3 }
        );
        assert!(parse_pad_command("CREATE 4").is_err());
        assert!(parse_pad_command("KEY 30 1").is_err());
        assert_eq!(
            parse_pad_command("REPORT 1 5 100 -200 0 0 255 0 -1 1").unwrap(),
            PadCommand::Report {
                slot: 1,
                buttons: 5,
                axes: [100, -200, 0, 0, 255, 0, -1, 1],
            }
        );
    }
}
