//! Managed seat accounts, port blocks, ledger state, IPC auth, pad-fd hardening (S2),
//! and seat-host contract rules (D6).

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

pub const MIN_SLOT: u8 = 1;
pub const MAX_SLOT: u8 = 8;
pub const DEFAULT_ACTIVE_LIMIT: u8 = 2;

pub const OWNER_PORT_MIN: u16 = 47_984;
pub const OWNER_PORT_MAX: u16 = 48_020;

pub const SEAT_PORT_ORIGIN: u16 = 48_000;
pub const SEAT_PORT_STRIDE: u16 = 100;
pub const SEAT_PORT_BELOW: u16 = 5;
pub const SEAT_PORT_ABOVE: u16 = 30;

pub const MAX_IPC_BYTES: usize = 64 * 1024;
pub const MAX_TRUST_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_PADS_PER_SEAT: usize = 4;

/// Allowed supplementary groups for managed seats: `render` only (never input/video/audio/wheel).
pub const SEAT_GROUPS: &[&str] = &["render"];

/// Native API prefixes hard-disabled on every seat host (D6).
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
    pub fn account_name(self) -> String {
        format!("rl-seat-{}", self.0)
    }
    pub fn base_port(self) -> u16 {
        SEAT_PORT_ORIGIN + u16::from(self.0) * SEAT_PORT_STRIDE
    }
    pub fn port_range(self) -> (u16, u16) {
        let base = self.base_port();
        (base - SEAT_PORT_BELOW, base + SEAT_PORT_ABOVE)
    }
}

pub fn parse_managed_account(name: &str) -> Result<SeatSlot, PolicyError> {
    let rest = name
        .strip_prefix("rl-seat-")
        .ok_or_else(|| PolicyError(format!("not a managed seat account: {name}")))?;
    if rest.len() != 1 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PolicyError(format!("invalid seat account name: {name}")));
    }
    SeatSlot::new(rest.parse().map_err(|_| PolicyError("bad slot".into()))?)
}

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

pub fn validate_display_name(name: &str) -> Result<(), PolicyError> {
    let t = name.trim();
    if t.is_empty() || t.len() > 48 || t.chars().any(|c| c.is_control() || c == ':') {
        return Err(PolicyError("invalid seat display name".into()));
    }
    Ok(())
}

pub fn expected_gecos(seat_id: &str) -> String {
    format!("rubylight-seat={seat_id}")
}

pub fn verify_managed_account_record(
    account: &str,
    gecos: &str,
    seat_id: &str,
) -> Result<SeatSlot, PolicyError> {
    let slot = parse_managed_account(account)?;
    validate_seat_id(seat_id)?;
    if gecos != expected_gecos(seat_id) {
        return Err(PolicyError(format!(
            "refusing operation on {account}: GECOS mismatch"
        )));
    }
    Ok(slot)
}

pub fn validate_owner_uid(uid: u32) -> Result<(), PolicyError> {
    if uid < 1000 || (60_001..=65_535).contains(&uid) || uid >= (1 << 31) {
        return Err(PolicyError(format!(
            "uid {uid} is not an ordinary user account"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

/// Authorizes control IPC on `/run/rubylight/seats.sock`: root or recorded owner UID only.
pub fn authorize_control_peer(
    peer: PeerCred,
    recorded_owner_uid: Option<u32>,
) -> Result<(), PolicyError> {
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

/// Hardens a seat-host process against same-UID token/fd theft (S2):
/// 1. Calls `prctl(PR_SET_DUMPABLE, 0)` so same-UID games cannot read `/proc/<pid>/{environ,mem,fd}`
///    or attach via `ptrace`.
/// 2. Marks the pre-authenticated pad-broker socket fd `FD_CLOEXEC` so no child (compositor,
///    Steam, or game) ever inherits it.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn harden_seat_host_process(pad_broker_fd: std::os::fd::RawFd) -> std::io::Result<()> {
    // SAFETY: `PR_SET_DUMPABLE` takes a scalar flag (0) with no pointer arguments.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `F_GETFD`/`F_SETFD` operate on `pad_broker_fd` with scalar flags.
    let flags = unsafe { libc::fcntl(pad_broker_fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(pad_broker_fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Framed IPC codec: 4-byte BE length + JSON capped at `MAX_IPC_BYTES`.
pub fn encode_ipc_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, PolicyError> {
    let body = serde_json::to_vec(msg).map_err(|e| PolicyError(format!("json encode: {e}")))?;
    if body.len() > MAX_IPC_BYTES {
        return Err(PolicyError("ipc payload exceeds limit".into()));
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
    if len == 0 || len > MAX_IPC_BYTES || bytes.len() != 4 + len {
        return Err(PolicyError("invalid ipc frame length".into()));
    }
    serde_json::from_slice(&bytes[4..]).map_err(|e| PolicyError(format!("json decode: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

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
        self.seats.push(SeatRecord {
            id,
            name: name.trim().to_owned(),
            slot,
            account: slot.account_name(),
            uid: None,
            state: SeatState::Stopped,
            assigned_devices: BTreeSet::new(),
        });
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositorPref {
    KwinWithGamescopeFallback,
    GamescopeOnly,
}

/// Non-secret contract environment written to `/run/rubylight/seats/<user>.env` (S2, D6).
/// Contains NO pad token or secret (`pads.sock` authenticates via kernel `SO_PEERCRED` MainPID).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatContractEnv {
    pub seat_id: String,
    pub seat_name: String,
    pub account: String,
    pub base_port: u16,
    pub config_dir: PathBuf,
    pub trust_dir: PathBuf,
    pub compositor_preference: CompositorPref,
}

impl SeatContractEnv {
    pub fn render(&self) -> Result<String, PolicyError> {
        validate_seat_id(&self.seat_id)?;
        validate_display_name(&self.seat_name)?;
        parse_managed_account(&self.account)?;
        if self
            .seat_name
            .chars()
            .any(|c| c == '"' || c == '\'' || c == '\\' || c == '\n')
        {
            return Err(PolicyError("invalid seat display name".into()));
        }
        for path in [&self.config_dir, &self.trust_dir] {
            let s = path.to_string_lossy();
            if !path.is_absolute() || s.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
                return Err(PolicyError("invalid contract path".into()));
            }
        }
        let comp = match self.compositor_preference {
            CompositorPref::KwinWithGamescopeFallback => "kwin_or_gamescope",
            CompositorPref::GamescopeOnly => "gamescope",
        };
        Ok(format!(
            "RUBYLIGHT_SEAT_CONTRACT=1\n\
             RUBYLIGHT_SEAT_ID={id}\n\
             RUBYLIGHT_SEAT_NAME={name}\n\
             RUBYLIGHT_SEAT_BASE_PORT={port}\n\
             RUBYLIGHT_CONFIG_DIR={cfg}\n\
             RUBYLIGHT_TRUST_DIR={trust}\n\
             RUBYLIGHT_WEB_CONSOLE=0\n\
             RUBYLIGHT_NO_TRAY=1\n\
             RUBYLIGHT_PAIRING=console_only\n\
             RUBYLIGHT_SEAT_COMPOSITOR={comp}\n",
            id = self.seat_id,
            name = self.seat_name.trim(),
            port = self.base_port,
            cfg = self.config_dir.display(),
            trust = self.trust_dir.display(),
        ))
    }
}

pub fn is_native_route_blocked_on_seat(path: &str) -> bool {
    SEAT_DISABLED_NATIVE_PREFIXES
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

pub fn is_trust_copy_file_allowed(file_name: &str) -> bool {
    matches!(
        file_name,
        "assigned-clients.json" | "seat-defaults.json" | "gpu-settings.json"
    )
}

pub fn has_path_traversal(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn managed_account_gecos_groups_and_ports() {
        assert_eq!(parse_managed_account("rl-seat-1").unwrap().number(), 1);
        assert!(parse_managed_account("rambo").is_err());
        assert!(
            verify_managed_account_record(
                "rl-seat-2",
                &expected_gecos("aabbccddeeff"),
                "aabbccddeeff"
            )
            .is_ok()
        );
        assert!(verify_managed_account_record("rl-seat-2", "wrong", "aabbccddeeff").is_err());
        assert_eq!(SEAT_GROUPS, &["render"]);

        let mut ranges = vec![(OWNER_PORT_MIN, OWNER_PORT_MAX)];
        for n in MIN_SLOT..=MAX_SLOT {
            let (lo, hi) = SeatSlot::new(n).unwrap().port_range();
            for &(a, b) in &ranges {
                assert!(hi < a || lo > b);
            }
            ranges.push((lo, hi));
        }
    }

    #[test]
    fn seat_contract_has_no_pad_token_and_hardens_process_fd_s2_d6() {
        let env = SeatContractEnv {
            seat_id: "001122334455".into(),
            seat_name: "Seat 1".into(),
            account: "rl-seat-1".into(),
            base_port: 48_100,
            config_dir: PathBuf::from("/var/lib/rubylight-seats/seats/001122334455/config"),
            trust_dir: PathBuf::from("/var/lib/rubylight-seats/trust/001122334455"),
            compositor_preference: CompositorPref::KwinWithGamescopeFallback,
        }
        .render()
        .unwrap();
        // S2: ZERO secret or token in environment!
        assert!(!env.contains("TOKEN"));
        assert!(!env.contains("SECRET"));
        assert!(env.contains("RUBYLIGHT_SEAT_NAME=Seat 1\n"));
        assert!(env.contains("RUBYLIGHT_WEB_CONSOLE=0\n"));
        assert!(env.contains("RUBYLIGHT_PAIRING=console_only\n"));
        for blocked in SEAT_DISABLED_NATIVE_PREFIXES {
            assert!(is_native_route_blocked_on_seat(blocked));
        }
        assert!(!is_trust_copy_file_allowed("key.pem"));

        // S2: harden_seat_host_process sets PR_SET_DUMPABLE=0 and FD_CLOEXEC on the pad socket fd,
        // and spawned children do not inherit it.
        let (a, _b) = UnixStream::pair().unwrap();
        let fd = a.as_raw_fd();
        harden_seat_host_process(fd).unwrap();
        #[allow(unsafe_code)]
        {
            assert_eq!(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) }, 0);
            assert_ne!(
                unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC,
                0
            );
        }
        // Child shell testing `<&fd` must fail because FD_CLOEXEC closed it across exec.
        let st = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("true <&{fd}")])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(
            !st.success(),
            "child inherited pad-broker fd despite FD_CLOEXEC"
        );
    }

    #[test]
    fn ipc_auth_and_framing() {
        let owner = PeerCred {
            pid: 10,
            uid: 1000,
            gid: 1000,
        };
        let seat = PeerCred {
            pid: 11,
            uid: 980,
            gid: 980,
        };
        assert!(authorize_control_peer(owner, Some(1000)).is_ok());
        assert!(authorize_control_peer(seat, Some(1000)).is_err());
        let frame = encode_ipc_frame(&serde_json::json!({"op": "list"})).unwrap();
        assert_eq!(
            decode_ipc_frame::<serde_json::Value>(&frame).unwrap()["op"],
            "list"
        );
        assert!(encode_ipc_frame(&"x".repeat(MAX_IPC_BYTES + 1)).is_err());
    }
}
