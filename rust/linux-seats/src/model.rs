//! Managed seat accounts, stream port blocks, ledger state, systemd drop-in rendering,
//! runtime paths, and udev sysfs `PHYS` `node-owner` policy.

use crate::mounts::LibraryMount;
use crate::network::SeatNet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

pub const MIN_SLOT: u8 = 1;
pub const MAX_SLOT: u8 = 8;
pub const DEFAULT_ACTIVE_LIMIT: u8 = 2;
pub const MAX_TRUST_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const SEAT_GROUPS: &[&str] = &["render"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError(pub String);
impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PolicyError {}
impl From<std::io::Error> for PolicyError {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}
impl From<serde_json::Error> for PolicyError {
    fn from(e: serde_json::Error) -> Self {
        Self(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SeatSlot(u8);

impl SeatSlot {
    pub fn new(slot: u8) -> Result<Self, PolicyError> {
        (MIN_SLOT..=MAX_SLOT)
            .contains(&slot)
            .then_some(Self(slot))
            .ok_or_else(|| PolicyError(format!("seat slot {slot} outside {MIN_SLOT}..={MAX_SLOT}")))
    }
    pub fn number(self) -> u8 {
        self.0
    }
    pub fn account_name(self) -> String {
        format!("rl-seat-{}", self.0)
    }
    pub fn base_port(self) -> u16 {
        48_000 + u16::from(self.0) * 100
    }
    /// Stream TCP ports ONLY: HTTPS (`n-5`), HTTP (`n`), RTSP (`n+21`). Never web (`n+1`) or guest (`n+2`).
    pub fn stream_tcp_ports(self) -> [u16; 3] {
        let n = self.base_port();
        [n - 5, n, n + 21]
    }
    /// Stream UDP ports ONLY: video (`n+9`), control (`n+10`), audio (`n+11`), mic (`n+13`).
    pub fn stream_udp_ports(self) -> [u16; 4] {
        let n = self.base_port();
        [n + 9, n + 10, n + 11, n + 13]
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
    if t.is_empty()
        || t.len() > 48
        || t.chars()
            .any(|c| c.is_control() || matches!(c, ':' | '.' | '"' | '\'' | '\\'))
    {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatPaths {
    pub state_dir: PathBuf,
    pub run_dir: PathBuf,
    pub stage_dir: PathBuf,
    pub systemd_run_dir: PathBuf,
}

impl Default for SeatPaths {
    fn default() -> Self {
        Self {
            state_dir: PathBuf::from("/var/lib/rubylight-seats"),
            run_dir: PathBuf::from("/run/rubylight"),
            stage_dir: PathBuf::from("/run/rubylight-seats/stage"),
            systemd_run_dir: PathBuf::from("/run/systemd/system"),
        }
    }
}

impl SeatPaths {
    pub fn pads_sock(&self) -> PathBuf {
        self.run_dir.join("pads.sock")
    }
    pub fn seats_live_file(&self) -> PathBuf {
        self.run_dir.join("seats-live.json")
    }
    pub fn vouched_dir(&self) -> PathBuf {
        self.run_dir.join("pads/vouched")
    }
    pub fn seat_env_file(&self, a: &str) -> PathBuf {
        self.run_dir.join("seats").join(format!("{a}.env"))
    }
    pub fn slice_dropin(&self, u: u32) -> PathBuf {
        self.systemd_run_dir
            .join(format!("user-{u}.slice.d/50-rubylight-seat.conf"))
    }
    pub fn service_dropin(&self, a: &str) -> PathBuf {
        self.systemd_run_dir.join(format!(
            "rubylight-seat@{a}.service.d/50-rubylight-seat.conf"
        ))
    }
    pub fn seat_data(&self, id: &str) -> PathBuf {
        self.state_dir.join("seats").join(id)
    }
    pub fn seat_trust(&self, id: &str) -> PathBuf {
        self.state_dir.join("trust").join(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatState {
    Stopped,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatRecord {
    pub id: String,
    pub name: String,
    pub slot: SeatSlot,
    pub account: String,
    pub uid: Option<u32>,
    pub state: SeatState,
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
            seats: vec![],
        })
    }

    pub fn add_seat(&mut self, id: String, name: String) -> Result<&SeatRecord, PolicyError> {
        validate_seat_id(&id)?;
        validate_display_name(&name)?;
        if self.seats.iter().any(|s| s.id == id) {
            return Err(PolicyError(format!("duplicate seat id {id}")));
        }
        let used: BTreeSet<u8> = self.seats.iter().map(|s| s.slot.number()).collect();
        let slot = (MIN_SLOT..=MAX_SLOT)
            .find(|n| !used.contains(n))
            .ok_or_else(|| PolicyError("all 8 seat slots are in use".into()))
            .and_then(SeatSlot::new)?;
        self.seats.push(SeatRecord {
            id,
            name: name.trim().into(),
            slot,
            account: slot.account_name(),
            uid: None,
            state: SeatState::Stopped,
        });
        Ok(self.seats.last().expect("pushed"))
    }

    pub fn can_start(&self, seat_id: &str) -> Result<&SeatRecord, PolicyError> {
        let seat = self
            .seats
            .iter()
            .find(|s| s.id == seat_id)
            .ok_or_else(|| PolicyError(format!("unknown seat {seat_id}")))?;
        if seat.state == SeatState::Running {
            return Ok(seat);
        }
        if self
            .seats
            .iter()
            .filter(|s| s.state == SeatState::Running)
            .count()
            >= usize::from(self.active_limit)
        {
            return Err(PolicyError(format!(
                "active seat limit ({}) reached",
                self.active_limit
            )));
        }
        Ok(seat)
    }
}

pub fn render_seat_env(
    seat_id: &str,
    seat_name: &str,
    account: &str,
    base_port: u16,
    config_dir: &Path,
    trust_dir: &Path,
) -> Result<String, PolicyError> {
    validate_seat_id(seat_id)?;
    validate_display_name(seat_name)?;
    parse_managed_account(account)?;
    for p in [config_dir, trust_dir] {
        let s = p.to_string_lossy();
        if !p.is_absolute() || s.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
            return Err(PolicyError("invalid contract path".into()));
        }
    }
    Ok(format!(
        "RUBYLIGHT_SEAT_CONTRACT=1\nRUBYLIGHT_SEAT_ID={seat_id}\nRUBYLIGHT_SEAT_NAME={}\n\
         RUBYLIGHT_SEAT_BASE_PORT={base_port}\nRUBYLIGHT_CONFIG_DIR={}\nRUBYLIGHT_TRUST_DIR={}\n\
         RUBYLIGHT_WEB_CONSOLE=0\nRUBYLIGHT_NO_TRAY=1\nRUBYLIGHT_PAIRING=console_only\n",
        seat_name.trim(),
        config_dir.display(),
        trust_dir.display(),
    ))
}

pub fn render_user_slice_dropin(uid: u32) -> Result<String, PolicyError> {
    if uid == 0 {
        return Err(PolicyError("refusing slice drop-in for uid 0".into()));
    }
    Ok(format!(
        "# Managed by rubylight-seats for uid {uid}.\n[Slice]\nMemoryAccounting=yes\nMemoryHigh=12288M\nMemoryMax=16384M\nTasksAccounting=yes\nTasksMax=4096\n"
    ))
}

/// Validates a literal GPU device node emitted in a seat drop-in (no `char-drm`, no `/dev/dri/card*`,
/// no `/dev/nvidia-modeset`, no globs).
pub fn is_valid_seat_gpu_device(s: &str) -> bool {
    if s.contains('*') || s.contains('[') || s.chars().any(char::is_control) {
        return false;
    }
    if let Some(rest) = s.strip_prefix("/dev/dri/renderD") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    if s == "/dev/nvidiactl" || s == "/dev/nvidia-uvm" {
        return true;
    }
    if let Some(rest) = s.strip_prefix("/dev/nvidia") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

pub fn render_seat_service_dropin(
    account: &str,
    uid: u32,
    slot: SeatSlot,
    seat_home: &Path,
    libs: &[LibraryMount],
    env_file: &Path,
    gpu_devices: &[PathBuf],
) -> Result<String, PolicyError> {
    if parse_managed_account(account)? != slot || uid == 0 {
        return Err(PolicyError("invalid account/slot/uid".into()));
    }
    let net = SeatNet::for_slot(slot);
    let mut out = format!(
        "# Managed by rubylight-seats.\n[Unit]\n\
         Requires=rubylight-seat-prepare@{account}.service\n\
         After=rubylight-seat-prepare@{account}.service\n\
         BindsTo=rubylight-seat-prepare@{account}.service\n[Service]\n\
         Slice=user-{uid}.slice\nNetworkNamespacePath={}\nEnvironmentFile={}\n\
         BindPaths={}\nBindReadOnlyPaths={}:/etc/resolv.conf\n",
        net.netns_path().display(),
        env_file.display(),
        seat_home.display(),
        net.resolv_conf_path().display(),
    );
    for dev in gpu_devices {
        let s = dev.to_string_lossy();
        if !is_valid_seat_gpu_device(&s) {
            return Err(PolicyError(format!(
                "invalid literal DeviceAllow path: {s}"
            )));
        }
        out.push_str(&format!("DeviceAllow={s} rw\n"));
    }
    for lib in libs {
        out.push_str(&format!(
            "BindReadOnlyPaths={}:{}\nBindReadOnlyPaths={}:{}\n",
            lib.stage_manifests.display(),
            lib.seat_steamapps.display(),
            lib.stage_common.display(),
            lib.seat_steamapps.join("common").display(),
        ));
        for (hp, sd) in &lib.private_dirs {
            out.push_str(&format!("BindPaths={}:{}\n", hp.display(), sd.display()));
        }
    }
    Ok(out)
}

pub fn read_phys_from_sysfs(sysfs_root: &Path, devpath: &str) -> Option<String> {
    let rel = devpath.strip_prefix('/')?;
    if has_path_traversal(Path::new(rel)) {
        return None;
    }
    let d = sysfs_root.join(rel);
    [d.join("device/phys"), d.join("phys")]
        .into_iter()
        .find_map(|p| {
            fs::read_to_string(p)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
}

pub fn decide_node_owner(
    phys: &str,
    vouched_account: Option<&str>,
    is_kbd_or_mouse: bool,
) -> String {
    if !phys.starts_with("rubylight-seat:") {
        return String::new();
    }
    if is_kbd_or_mouse {
        return "RL_SEAT_REFUSED=1\n".into();
    }
    match vouched_account {
        Some(a) if parse_managed_account(a).is_ok() => {
            format!("RL_SEAT_USER={a}\nRL_SEAT=seat-{a}\n")
        }
        _ => "RL_SEAT_REFUSED=1\n".into(),
    }
}

pub fn vouch_filename(phys: &str) -> Result<String, PolicyError> {
    if !phys.starts_with("rubylight-seat:")
        || phys.len() > 63
        || !phys
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        return Err(PolicyError("invalid rubylight-seat phys stamp".into()));
    }
    Ok(phys.replace(':', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_ports_gpu_rules_polkit_and_node_owner_f1_f2_f5_s2_s3() {
        for n in MIN_SLOT..=MAX_SLOT {
            let s = SeatSlot::new(n).unwrap();
            let b = s.base_port();
            assert!(
                !s.stream_tcp_ports().contains(&(b + 1))
                    && !s.stream_tcp_ports().contains(&(b + 2))
            );
            assert!(
                !s.stream_udp_ports().contains(&(b + 1))
                    && !s.stream_udp_ports().contains(&(b + 2))
            );
        }
        let unit = include_str!("../packaging/rubylight-seat@.service");
        for l in unit.lines().filter(|l| l.starts_with("DeviceAllow=")) {
            assert!(
                !l.contains('*')
                    && !l.contains('[')
                    && !l.contains("char-hidraw")
                    && !l.contains("char-drm"),
                "bad {l}"
            );
        }
        assert!(
            !unit.contains("DeviceAllow=char-drm")
                && unit.contains("InaccessiblePaths=-/run/dbus/system_bus_socket")
        );
        assert!(
            include_str!("../packaging/95-rubylight-seats.rules").contains("event*|js[0-9]*")
                && !include_str!("../packaging/95-rubylight-seats.rules")
                    .contains("SUBSYSTEM==\"hidraw|input\"")
        );
        let polkit = include_str!("../packaging/00-rubylight-seats.rules");
        assert!(polkit.contains("return polkit.Result.NO;") && !polkit.contains("var blocked"));
        let one_card = render_seat_service_dropin(
            "rl-seat-1",
            980,
            SeatSlot::new(1).unwrap(),
            Path::new("/h"),
            &[],
            Path::new("/run/e"),
            &[PathBuf::from("/dev/dri/renderD128")],
        )
        .unwrap();
        assert!(one_card.contains("DeviceAllow=/dev/dri/renderD128 rw\n"));
        assert!(!one_card.contains("card0") && !one_card.contains("char-drm"));
        let two_cards = render_seat_service_dropin(
            "rl-seat-1",
            980,
            SeatSlot::new(1).unwrap(),
            Path::new("/h"),
            &[],
            Path::new("/run/e"),
            &[
                PathBuf::from("/dev/dri/renderD128"),
                PathBuf::from("/dev/dri/renderD129"),
                PathBuf::from("/dev/nvidia0"),
            ],
        )
        .unwrap();
        assert!(
            two_cards.contains("DeviceAllow=/dev/dri/renderD128 rw\n")
                && two_cards.contains("DeviceAllow=/dev/dri/renderD129 rw\n")
                && two_cards.contains("DeviceAllow=/dev/nvidia0 rw\n")
        );
        for bad in [
            "/dev/dri/card0",
            "/dev/dri/card1",
            "/dev/dri/renderD*",
            "char-drm",
            "/dev/nvidia[0-9]*",
            "/dev/nvidia-modeset",
        ] {
            assert!(
                render_seat_service_dropin(
                    "rl-seat-1",
                    980,
                    SeatSlot::new(1).unwrap(),
                    Path::new("/h"),
                    &[],
                    Path::new("/run/e"),
                    &[PathBuf::from(bad)],
                )
                .is_err(),
                "must reject {bad}"
            );
        }
        assert!(render_user_slice_dropin(0).is_err());

        let env = render_seat_env(
            "001122334455",
            "Seat 1",
            "rl-seat-1",
            48_100,
            Path::new("/c"),
            Path::new("/t"),
        )
        .unwrap();
        assert!(
            !env.contains("TOKEN")
                && !env.contains("SECRET")
                && env.contains("RUBYLIGHT_SEAT_NAME=Seat 1\n")
        );
        assert!(validate_display_name("bad.name").is_err());

        let tmp = tempfile::tempdir().unwrap();
        let dev = tmp
            .path()
            .join("devices/virtual/input/input9/event7/device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("phys"), "rubylight-seat:001122334455:aa\n").unwrap();
        let phys =
            read_phys_from_sysfs(tmp.path(), "/devices/virtual/input/input9/event7").unwrap();
        assert_eq!(
            decide_node_owner(&phys, Some("rl-seat-1"), false),
            "RL_SEAT_USER=rl-seat-1\nRL_SEAT=seat-rl-seat-1\n"
        );
        assert_eq!(decide_node_owner(&phys, None, false), "RL_SEAT_REFUSED=1\n");
        assert_eq!(
            decide_node_owner(&phys, Some("rl-seat-1"), true),
            "RL_SEAT_REFUSED=1\n"
        );
        assert!(read_phys_from_sysfs(tmp.path(), "/../../etc/passwd").is_none());
    }
}
