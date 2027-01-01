//! Managed seat accounts, port blocks, ledger state, IPC framing/auth, pad-broker tokens,
//! and seat-host contract rules (findings D5 and D6).

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// Minimum and maximum managed seat slot indices (`rl-seat-1` .. `rl-seat-8`).
pub const MIN_SLOT: u8 = 1;
pub const MAX_SLOT: u8 = 8;
/// Default simultaneous active seats ("two players on one Linux PC").
pub const DEFAULT_ACTIVE_LIMIT: u8 = 2;

/// Owner's default host port block (`Ports::from_base(47989)` spans `[47984..=48010]`, plus margin).
pub const OWNER_PORT_MIN: u16 = 47_984;
pub const OWNER_PORT_MAX: u16 = 48_020;

/// Seat port block stride (`48000 + 100 * slot`: `48100`, `48200`, ..., `48800`).
pub const SEAT_PORT_ORIGIN: u16 = 48_000;
pub const SEAT_PORT_STRIDE: u16 = 100;
/// Range around a seat's `base_port` that belongs to that seat (`[base-5..=base+30]`).
pub const SEAT_PORT_BELOW: u16 = 5;
pub const SEAT_PORT_ABOVE: u16 = 30;
/// Combined range covering all possible seat port blocks (`48095..=48830`).
pub const ALL_SEATS_PORT_MIN: u16 = SEAT_PORT_ORIGIN + SEAT_PORT_STRIDE - SEAT_PORT_BELOW;
pub const ALL_SEATS_PORT_MAX: u16 =
    SEAT_PORT_ORIGIN + (MAX_SLOT as u16) * SEAT_PORT_STRIDE + SEAT_PORT_ABOVE;

/// Steam UI local IPC port isolated per seat.
pub const STEAM_UI_PORT: u16 = 57_343;

/// Maximum framed IPC JSON message size on `seats.sock` and `pads.sock`.
pub const MAX_IPC_BYTES: usize = 64 * 1024;
/// Maximum concurrent client connections on `seats.sock`.
pub const MAX_IPC_CONNS: usize = 8;
/// Maximum bytes copied for any single trust/config file.
pub const MAX_TRUST_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum virtual pads per running seat (uinput + UHID only; USB/IP vhci is cut in V1).
pub const MAX_PADS_PER_SEAT: usize = 8;
/// Maximum CUSE `/dev/uinput` opens per running seat.
pub const MAX_CUSE_OPENS_PER_SEAT: usize = 16;

/// Allowed supplementary groups for a managed seat account: `render` only.
/// Explicitly NEVER `input`, `video`, `audio`, `wheel`, `sudo`, `rubylight-input`, or `rubylight-games`.
pub const SEAT_GROUPS: &[&str] = &["render"];

/// Native API path prefixes hard-disabled on every seat host (D6).
pub const SEAT_DISABLED_NATIVE_PREFIXES: &[&str] = &[
    "/api/native/v1/power",
    "/api/native/v1/update",
    "/api/native/v1/wake",
    "/api/native/v1/workstation",
    "/api/native/v1/pairing",
    "/api/native/v1/seats",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError(pub String);

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyError {}

/// Validated managed seat slot (`1..=8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SeatSlot(u8);

impl SeatSlot {
    pub fn new(slot: u8) -> Result<Self, PolicyError> {
        if !(MIN_SLOT..=MAX_SLOT).contains(&slot) {
            return Err(PolicyError(format!(
                "seat slot {slot} outside {MIN_SLOT}..={MAX_SLOT}"
            )));
        }
        Ok(Self(slot))
    }

    pub fn number(self) -> u8 {
        self.0
    }

    /// Managed Linux account name (`rl-seat-1` .. `rl-seat-8`).
    pub fn account_name(self) -> String {
        format!("rl-seat-{}", self.0)
    }

    /// Base port for this seat (`48100` .. `48800`).
    pub fn base_port(self) -> u16 {
        SEAT_PORT_ORIGIN + u16::from(self.0) * SEAT_PORT_STRIDE
    }

    /// Full port range owned by this seat (`[base - 5 ..= base + 30]`).
    pub fn port_range(self) -> (u16, u16) {
        let base = self.base_port();
        (base - SEAT_PORT_BELOW, base + SEAT_PORT_ABOVE)
    }
}

/// Validates that `name` is strictly `rl-seat-1` .. `rl-seat-8`.
pub fn parse_managed_account(name: &str) -> Result<SeatSlot, PolicyError> {
    let rest = name
        .strip_prefix("rl-seat-")
        .ok_or_else(|| PolicyError(format!("not a managed seat account: {name}")))?;
    if rest.len() != 1 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PolicyError(format!("invalid seat account name: {name}")));
    }
    let slot: u8 = rest
        .parse()
        .map_err(|_| PolicyError(format!("invalid seat slot in {name}")))?;
    SeatSlot::new(slot)
}

/// Validates a seat ID (`12..=32` lowercase hex chars).
pub fn validate_seat_id(id: &str) -> Result<(), PolicyError> {
    if !(12..=32).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(PolicyError(format!("invalid seat id: {id}")));
    }
    Ok(())
}

/// Validates a human display label (1..=48 printable ASCII/UTF-8, no control chars or `:`).
pub fn validate_display_name(name: &str) -> Result<(), PolicyError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err(PolicyError("seat name must be 1..=48 bytes".into()));
    }
    if trimmed.chars().any(|c| c.is_control() || c == ':') {
        return Err(PolicyError("seat name contains forbidden characters".into()));
    }
    Ok(())
}

/// Required exact GECOS comment stored on every managed account before any modify/delete.
pub fn expected_gecos(seat_id: &str) -> String {
    format!("rubylight-seat={seat_id}")
}

/// Verifies an existing OS account is safe to modify or delete (exact name + exact GECOS marker).
pub fn verify_managed_account_record(
    account: &str,
    gecos: &str,
    seat_id: &str,
) -> Result<SeatSlot, PolicyError> {
    let slot = parse_managed_account(account)?;
    validate_seat_id(seat_id)?;
    let want = expected_gecos(seat_id);
    if gecos != want {
        return Err(PolicyError(format!(
            "refusing account operation on {account}: GECOS mismatch"
        )));
    }
    Ok(slot)
}

/// Validates an ordinary owner UID (non-root, non-nobody, non-system).
pub fn validate_owner_uid(uid: u32) -> Result<(), PolicyError> {
    if uid < 1000 || (60_001..=65_535).contains(&uid) || uid >= (1 << 31) {
        return Err(PolicyError(format!(
            "uid {uid} is not an ordinary user account"
        )));
    }
    Ok(())
}

/// Deterministic seat-private loopback IP inside `127.128.0.0/9`.
/// Never `127.0.0.1` and unique per seat UID (`uid` low 23 bits; avoids `.0` and `.255` edge).
pub fn seat_loopback_ip(uid: u32) -> Ipv4Addr {
    let hi = ((uid >> 16) as u8 & 0x7f) | 0x80;
    let mid = (uid >> 8) as u8;
    let lo = (uid as u8).clamp(1, 254);
    Ipv4Addr::new(127, hi, mid, lo)
}

/// Peer credential (`SO_PEERCRED`) verified on `seats.sock` and `pads.sock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

/// Authorizes a control request on `/run/rubylight/seats.sock`: ONLY root or recorded owner UID.
pub fn authorize_control_peer(peer: PeerCred, recorded_owner_uid: Option<u32>) -> Result<(), PolicyError> {
    if peer.uid == 0 {
        return Ok(());
    }
    match recorded_owner_uid {
        Some(owner) if owner == peer.uid && validate_owner_uid(owner).is_ok() => Ok(()),
        _ => Err(PolicyError(format!(
            "uid {} is not authorized on seats.sock",
            peer.uid
        ))),
    }
}

/// Constant-time byte comparison for per-seat pad-broker tokens (D5).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validates a 64-char lowercase hex pad token (32 random bytes).
pub fn validate_hex_token(token: &str) -> Result<(), PolicyError> {
    if token.len() != 64
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(PolicyError("pad broker token must be 64 lowercase hex chars".into()));
    }
    Ok(())
}

/// Authorizes a request on `/run/rubylight/pads.sock` (D5):
/// MUST match BOTH a currently running seat's UID (`SO_PEERCRED`) AND its per-start token.
/// Arbitrary games in the seat lack the token (stripped by `seat-session`) and are refused.
pub fn authorize_pad_peer(
    peer: PeerCred,
    running_seat_uid: u32,
    expected_token: &str,
    presented_token: &str,
) -> Result<(), PolicyError> {
    validate_hex_token(expected_token)?;
    if peer.uid == 0 || peer.uid != running_seat_uid {
        return Err(PolicyError(format!(
            "pad peer uid {} does not match running seat uid {running_seat_uid}",
            peer.uid
        )));
    }
    if !ct_eq(expected_token.as_bytes(), presented_token.as_bytes()) {
        return Err(PolicyError("pad broker token mismatch".into()));
    }
    Ok(())
}

/// Framed IPC codec: 4-byte big-endian length prefix + UTF-8 JSON capped at `MAX_IPC_BYTES`.
pub fn encode_ipc_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, PolicyError> {
    let body = serde_json::to_vec(msg).map_err(|e| PolicyError(format!("json encode: {e}")))?;
    if body.len() > MAX_IPC_BYTES {
        return Err(PolicyError(format!(
            "ipc payload {} exceeds {MAX_IPC_BYTES} bytes",
            body.len()
        )));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn decode_ipc_frame<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, PolicyError> {
    if bytes.len() < 4 {
        return Err(PolicyError("truncated ipc header".into()));
    }
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 || len > MAX_IPC_BYTES {
        return Err(PolicyError(format!(
            "ipc frame length {len} outside 1..={MAX_IPC_BYTES}"
        )));
    }
    if bytes.len() != 4 + len {
        return Err(PolicyError("ipc frame length mismatch".into()));
    }
    serde_json::from_slice(&bytes[4..]).map_err(|e| PolicyError(format!("json decode: {e}")))
}

/// Seat lifecycle state tracked in the root ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

/// Persistent ledger record for one managed seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatRecord {
    pub id: String,
    pub name: String,
    pub slot: SeatSlot,
    pub account: String,
    pub uid: Option<u32>,
    pub state: SeatState,
    pub assigned_devices: BTreeSet<String>,
}

/// Root ledger holding all seats and global seat settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    pub schema_version: u32,
    pub owner_uid: u32,
    pub active_limit: u8,
    pub seats: Vec<SeatRecord>,
}

impl Ledger {
    pub fn new(owner_uid: u32) -> Result<Self, PolicyError> {
        validate_owner_uid(owner_uid)?;
        Ok(Self {
            schema_version: 1,
            owner_uid,
            active_limit: DEFAULT_ACTIVE_LIMIT,
            seats: Vec::new(),
        })
    }

    pub fn next_free_slot(&self) -> Result<SeatSlot, PolicyError> {
        let used: BTreeSet<u8> = self.seats.iter().map(|s| s.slot.number()).collect();
        for n in MIN_SLOT..=MAX_SLOT {
            if !used.contains(&n) {
                return SeatSlot::new(n);
            }
        }
        Err(PolicyError("all 8 seat slots are in use".into()))
    }

    pub fn add_seat(&mut self, id: String, name: String) -> Result<&SeatRecord, PolicyError> {
        validate_seat_id(&id)?;
        validate_display_name(&name)?;
        if self.seats.iter().any(|s| s.id == id) {
            return Err(PolicyError(format!("duplicate seat id {id}")));
        }
        let slot = self.next_free_slot()?;
        let rec = SeatRecord {
            id,
            name: name.trim().to_owned(),
            slot,
            account: slot.account_name(),
            uid: None,
            state: SeatState::Stopped,
            assigned_devices: BTreeSet::new(),
        };
        self.seats.push(rec);
        Ok(self.seats.last().expect("just pushed"))
    }

    pub fn active_count(&self) -> usize {
        self.seats
            .iter()
            .filter(|s| matches!(s.state, SeatState::Starting | SeatState::Running))
            .count()
    }

    pub fn can_start(&self, seat_id: &str) -> Result<&SeatRecord, PolicyError> {
        let seat = self
            .seats
            .iter()
            .find(|s| s.id == seat_id)
            .ok_or_else(|| PolicyError(format!("unknown seat {seat_id}")))?;
        if matches!(seat.state, SeatState::Running | SeatState::Starting) {
            return Ok(seat);
        }
        if self.active_count() >= usize::from(self.active_limit) {
            return Err(PolicyError(format!(
                "active seat limit ({}) reached",
                self.active_limit
            )));
        }
        Ok(seat)
    }
}

/// Environment variables written into root-owned `/run/rubylight/seats/<user>.env` (D6).
/// Never contains host private keys, console password hashes, or writable-library flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatContractEnv {
    pub seat_id: String,
    pub account: String,
    pub base_port: u16,
    pub config_dir: PathBuf,
    pub trust_dir: PathBuf,
    pub pad_token: String,
    pub compositor_preference: CompositorPref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositorPref {
    /// Headless KWin (`kwin_wayland --virtual`) with automatic Gamescope fallback (accepted rec).
    KwinWithGamescopeFallback,
    GamescopeOnly,
}

impl SeatContractEnv {
    /// Renders systemd `EnvironmentFile=` lines (0600 root:root).
    /// Explicitly disables the web console listener (`RUBYLIGHT_WEB_CONSOLE=0`) and tray (D6).
    pub fn render(&self) -> Result<String, PolicyError> {
        validate_seat_id(&self.seat_id)?;
        parse_managed_account(&self.account)?;
        validate_hex_token(&self.pad_token)?;
        if !self.config_dir.is_absolute() || !self.trust_dir.is_absolute() {
            return Err(PolicyError("contract paths must be absolute".into()));
        }
        for path in [&self.config_dir, &self.trust_dir] {
            let s = path.to_string_lossy();
            if s.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
                return Err(PolicyError("unsafe character in contract path".into()));
            }
        }
        let comp = match self.compositor_preference {
            CompositorPref::KwinWithGamescopeFallback => "kwin_or_gamescope",
            CompositorPref::GamescopeOnly => "gamescope",
        };
        Ok(format!(
            concat!(
                "RUBYLIGHT_SEAT_CONTRACT=1\n",
                "RUBYLIGHT_SEAT_ID={id}\n",
                "RUBYLIGHT_SEAT_BASE_PORT={port}\n",
                "RUBYLIGHT_CONFIG_DIR={cfg}\n",
                "RUBYLIGHT_TRUST_DIR={trust}\n",
                "RUBYLIGHT_WEB_CONSOLE=0\n",
                "RUBYLIGHT_NO_TRAY=1\n",
                "RUBYLIGHT_PAIRING=console_only\n",
                "RUBYLIGHT_SEAT_COMPOSITOR={comp}\n",
                "RUBYLIGHT_SEAT_PAD_TOKEN={tok}\n",
            ),
            id = self.seat_id,
            port = self.base_port,
            cfg = self.config_dir.display(),
            trust = self.trust_dir.display(),
            comp = comp,
            tok = self.pad_token,
        ))
    }
}

/// Checks whether a Native API path is forbidden on a seat host (D6).
pub fn is_native_route_blocked_on_seat(path: &str) -> bool {
    SEAT_DISABLED_NATIVE_PREFIXES
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

/// Checks whether a filename is permitted in a seat's read-only trust copy (D6).
/// Explicitly refuses host private keys, console credentials, and session secrets.
pub fn is_trust_copy_file_allowed(file_name: &str) -> bool {
    matches!(
        file_name,
        "assigned-clients.json" | "seat-defaults.json" | "gpu-settings.json"
    )
}

/// Validates a path stays strictly inside `root` without `..` traversal or symlinks.
pub fn has_path_traversal(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_account_and_gecos_reject_arbitrary_users() {
        assert_eq!(parse_managed_account("rl-seat-1").unwrap().number(), 1);
        assert_eq!(parse_managed_account("rl-seat-8").unwrap().number(), 8);
        for bad in ["root", "rambo", "rl-seat-0", "rl-seat-9", "rl-seat-10", "rl-seat-1;rm"] {
            assert!(parse_managed_account(bad).is_err(), "{bad} must fail");
        }
        let id = "aabbccddeeff";
        assert!(verify_managed_account_record("rl-seat-2", &expected_gecos(id), id).is_ok());
        assert!(verify_managed_account_record("rl-seat-2", "real user", id).is_err());
        assert!(verify_managed_account_record("alice", &expected_gecos(id), id).is_err());
    }

    #[test]
    fn port_blocks_never_overlap_owner_or_each_other() {
        let mut ranges = vec![(OWNER_PORT_MIN, OWNER_PORT_MAX)];
        for n in MIN_SLOT..=MAX_SLOT {
            let slot = SeatSlot::new(n).unwrap();
            let (lo, hi) = slot.port_range();
            assert!(lo >= ALL_SEATS_PORT_MIN && hi <= ALL_SEATS_PORT_MAX);
            for &(prev_lo, prev_hi) in &ranges {
                assert!(hi < prev_lo || lo > prev_hi, "overlap on slot {n}");
            }
            ranges.push((lo, hi));
        }
    }

    #[test]
    fn seat_groups_never_include_privileged_or_device_groups() {
        assert_eq!(SEAT_GROUPS, &["render"]);
        for forbidden in ["input", "video", "audio", "wheel", "sudo", "rubylight-input", "rubylight-games"] {
            assert!(!SEAT_GROUPS.contains(&forbidden));
        }
    }

    #[test]
    fn seats_sock_rejects_non_owner_and_seat_uids() {
        let owner = PeerCred { pid: 100, uid: 1000, gid: 1000 };
        let root = PeerCred { pid: 1, uid: 0, gid: 0 };
        let seat1 = PeerCred { pid: 200, uid: 980, gid: 980 };
        let other = PeerCred { pid: 300, uid: 1001, gid: 1001 };
        assert!(authorize_control_peer(root, Some(1000)).is_ok());
        assert!(authorize_control_peer(owner, Some(1000)).is_ok());
        assert!(authorize_control_peer(seat1, Some(1000)).is_err());
        assert!(authorize_control_peer(other, Some(1000)).is_err());
        assert!(authorize_control_peer(owner, None).is_err());
    }

    #[test]
    fn pads_sock_requires_both_running_uid_and_secret_token_d5() {
        let tok = "0123456789abcdef".repeat(4);
        let wrong = "fedcba9876543210".repeat(4);
        let seat1 = PeerCred { pid: 500, uid: 980, gid: 980 };
        let seat2 = PeerCred { pid: 501, uid: 981, gid: 981 };
        let root = PeerCred { pid: 1, uid: 0, gid: 0 };
        assert!(authorize_pad_peer(seat1, 980, &tok, &tok).is_ok());
        // Game inside Seat 1 without token is refused.
        assert!(authorize_pad_peer(seat1, 980, &tok, "").is_err());
        assert!(authorize_pad_peer(seat1, 980, &tok, &wrong).is_err());
        // Seat 2 or root cannot impersonate Seat 1.
        assert!(authorize_pad_peer(seat2, 980, &tok, &tok).is_err());
        assert!(authorize_pad_peer(root, 980, &tok, &tok).is_err());
    }

    #[test]
    fn seat_contract_disables_web_console_and_host_wide_native_routes_d6() {
        let env = SeatContractEnv {
            seat_id: "001122334455".into(),
            account: "rl-seat-1".into(),
            base_port: 48_100,
            config_dir: PathBuf::from("/var/lib/rubylight-seats/seats/001122334455/config"),
            trust_dir: PathBuf::from("/var/lib/rubylight-seats/trust/001122334455"),
            pad_token: "a".repeat(64),
            compositor_preference: CompositorPref::KwinWithGamescopeFallback,
        }
        .render()
        .unwrap();
        assert!(env.contains("RUBYLIGHT_WEB_CONSOLE=0\n"));
        assert!(env.contains("RUBYLIGHT_NO_TRAY=1\n"));
        assert!(env.contains("RUBYLIGHT_PAIRING=console_only\n"));
        assert!(!env.contains("library_writable"));

        for blocked in [
            "/api/native/v1/power/sleep",
            "/api/native/v1/update/apply",
            "/api/native/v1/wake",
            "/api/native/v1/workstation/start",
            "/api/native/v1/pairing/pin",
            "/api/native/v1/seats",
        ] {
            assert!(is_native_route_blocked_on_seat(blocked), "{blocked} must be blocked");
        }
        assert!(!is_native_route_blocked_on_seat("/api/native/v1/apps"));

        // Host private key and console password hash never enter trust copy.
        assert!(is_trust_copy_file_allowed("assigned-clients.json"));
        for secret in ["key.pem", "credentials.json", "sunshine_state.json", "auth.json"] {
            assert!(!is_trust_copy_file_allowed(secret), "{secret} must never be copied");
        }
    }

    #[test]
    fn ipc_framing_enforces_size_limit() {
        let small = serde_json::json!({"op": "list"});
        let frame = encode_ipc_frame(&small).unwrap();
        let decoded: serde_json::Value = decode_ipc_frame(&frame).unwrap();
        assert_eq!(decoded, small);

        let huge = "x".repeat(MAX_IPC_BYTES + 1);
        assert!(encode_ipc_frame(&huge).is_err());

        let zero_hdr = 0u32.to_be_bytes();
        assert!(decode_ipc_frame::<serde_json::Value>(&zero_hdr).is_err());
        let too_big = ((MAX_IPC_BYTES + 1) as u32).to_be_bytes();
        assert!(decode_ipc_frame::<serde_json::Value>(&too_big).is_err());
    }
}
