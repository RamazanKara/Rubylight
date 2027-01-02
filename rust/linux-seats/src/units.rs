//! Systemd slice/service generators (S1, S4, S5), Polkit lockdown (D4), CUSE allowlist
//! and udev sysfs `PHYS` `node-owner` policy (S3, D5).

use crate::model::{PolicyError, SeatSlot, parse_managed_account};
use crate::mounts::SeatMountPlan;
use crate::network::SeatNet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceLimits {
    pub memory_high_mib: u32,
    pub memory_max_mib: u32,
    pub tasks_max: u32,
}

impl Default for SliceLimits {
    fn default() -> Self {
        Self {
            memory_high_mib: 12 * 1024,
            memory_max_mib: 16 * 1024,
            tasks_max: 4096,
        }
    }
}

pub fn render_user_slice_dropin(uid: u32, limits: SliceLimits) -> Result<String, PolicyError> {
    if limits.memory_high_mib == 0 || limits.memory_max_mib < limits.memory_high_mib || limits.tasks_max < 64 {
        return Err(PolicyError("invalid slice limits".into()));
    }
    Ok(format!(
        "# Managed by rubylight-seats for seat uid {uid}.\n\
         [Slice]\n\
         MemoryAccounting=yes\n\
         MemoryHigh={}M\n\
         MemoryMax={}M\n\
         TasksAccounting=yes\n\
         TasksMax={}\n",
        limits.memory_high_mib, limits.memory_max_mib, limits.tasks_max
    ))
}

/// Renders the hardened drop-in for `rubylight-seat@<user>.service` (S1, S3, S4, S5).
/// - `NetworkNamespacePath=/run/netns/rl-seat-<k>` (S1: isolated netns + abstract sockets).
/// - `Requires=` / `After=` / `BindsTo=rubylight-seat-prepare@<user>.service` (fail-closed!).
/// - `ProtectProc=invisible` + `DevicePolicy=closed` + render-only `DeviceAllow=` (S5).
/// - Mounts ONLY `steamapps/common` + RO manifests stage (NEVER whole `steamapps/`, S4).
pub fn render_seat_service_dropin(
    account: &str,
    uid: u32,
    slot: SeatSlot,
    plan: &SeatMountPlan,
    env_file: &Path,
    nvidia_present: bool,
) -> Result<String, PolicyError> {
    if parse_managed_account(account)? != slot {
        return Err(PolicyError("account/slot mismatch".into()));
    }
    let net = SeatNet::for_slot(slot);
    let mut out = format!(
        "# Managed by rubylight-seats; regenerated on every seat start.\n\
         [Unit]\n\
         Requires=rubylight-seat-prepare@{account}.service\n\
         After=rubylight-seat-prepare@{account}.service\n\
         BindsTo=rubylight-seat-prepare@{account}.service\n\
         [Service]\n\
         Slice=user-{uid}.slice\n\
         NetworkNamespacePath={netns}\n\
         EnvironmentFile={env}\n\
         ProtectProc=invisible\n\
         PrivateTmp=yes\n\
         PrivateIPC=yes\n\
         TemporaryFileSystem=/dev/shm:mode=1777,size=512M\n\
         ProtectHome=tmpfs\n\
         BindPaths={home}\n\
         TemporaryFileSystem=/run/media:mode=0755\n\
         DevicePolicy=closed\n\
         DeviceAllow=/dev/null rw\n\
         DeviceAllow=/dev/zero rw\n\
         DeviceAllow=/dev/full rw\n\
         DeviceAllow=/dev/random r\n\
         DeviceAllow=/dev/urandom r\n\
         DeviceAllow=/dev/tty rw\n\
         DeviceAllow=/dev/dri/renderD* rw\n",
        netns = net.netns_path().display(),
        env = env_file.display(),
        home = plan.seat_home.display(),
    );
    if nvidia_present {
        out.push_str(
            "DeviceAllow=/dev/nvidiactl rw\n\
             DeviceAllow=/dev/nvidia-uvm rw\n\
             DeviceAllow=/dev/nvidia[0-9]* rw\n",
        );
    }
    for lib in &plan.libraries {
        // S4: RO stage_manifests holds ONLY appmanifest_*.acf + empty subdirs; RO stage_common is idmapped.
        out.push_str(&format!(
            "BindReadOnlyPaths={}:{}\n\
             BindReadOnlyPaths={}:{}\n",
            lib.stage_manifests.display(),
            lib.seat_steamapps.display(),
            lib.stage_common.display(),
            lib.seat_steamapps.join("common").display(),
        ));
        for (_, host_priv, seat_dst) in &lib.private_dirs {
            out.push_str(&format!("BindPaths={}:{}\n", host_priv.display(), seat_dst.display()));
        }
    }
    Ok(out)
}

pub fn render_polkit_rule() -> &'static str {
    "// Managed by rubylight-seats: deny system-level Polkit actions to managed seats (D4).\n\
     polkit.addRule(function(action, subject) {\n\
     \x20   if (!/^rl-seat-[1-8]$/.test(subject.user)) { return undefined; }\n\
     \x20   var blocked = [\n\
     \x20       \"org.freedesktop.login1.\", \"org.freedesktop.NetworkManager.\",\n\
     \x20       \"org.freedesktop.UDisks2.\", \"org.freedesktop.UPower.\",\n\
     \x20       \"org.bluez.\", \"org.freedesktop.systemd1.\"\n\
     \x20   ];\n\
     \x20   for (var i = 0; i < blocked.length; i++) {\n\
     \x20       if (action.id.indexOf(blocked[i]) === 0) { return polkit.Result.NO; }\n\
     \x20   }\n\
     \x20   return undefined;\n\
     });\n"
}

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const EV_MSC: u16 = 0x04;
pub const EV_SW: u16 = 0x05;
pub const EV_LED: u16 = 0x11;
pub const EV_FF: u16 = 0x15;

pub fn cuse_event_type_allowed(ev_type: u16) -> bool {
    matches!(ev_type, EV_SYN | EV_KEY | EV_ABS | EV_MSC | EV_FF)
}
pub fn cuse_key_bit_allowed(code: u16) -> bool {
    matches!(code, 0x120..=0x13f | 0x220..=0x223 | 0x2c0..=0x2e7)
}
pub fn cuse_abs_bit_allowed(code: u16) -> bool {
    code <= 0x17
}

pub fn validate_cuse_node(is_char_dev: bool, uid: u32, gid: u32, mode: u32) -> Result<(), PolicyError> {
    if !is_char_dev || uid != 0 || gid != 0 || (mode & 0o777) != 0o600 {
        return Err(PolicyError(format!(
            "refusing CUSE: /dev/cuse must be char root:root 0600 (got char={is_char_dev} {uid}:{gid} {:04o})",
            mode & 0o777
        )));
    }
    Ok(())
}

/// Reads `phys` directly from sysfs for a udev `DEVPATH` (S3: never relies on non-existent `ENV{PHYS}`).
/// Checks `<sysfs><devpath>/device/phys`, then `<sysfs><devpath>/phys`, then `HID_PHYS=` in
/// `<sysfs><devpath>/device/uevent`. Rejects `..` traversal in `devpath`.
pub fn read_phys_from_sysfs(sysfs_root: &Path, devpath: &str) -> Option<String> {
    let rel = devpath.strip_prefix('/')?;
    let rel_path = Path::new(rel);
    if rel_path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let dev_dir = sysfs_root.join(rel_path);
    for cand in [dev_dir.join("device/phys"), dev_dir.join("phys")] {
        if let Ok(s) = fs::read_to_string(&cand) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    if let Ok(uevent) = fs::read_to_string(dev_dir.join("device/uevent")) {
        for line in uevent.lines() {
            if let Some(val) = line.strip_prefix("HID_PHYS=") {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeOwnerDecision {
    AssignSeat { account: String, logind_seat: String },
    RefuseRootOnly,
    LeaveHostUnchanged,
}

pub fn decide_node_owner(phys: &str, vouched_account: Option<&str>, is_kbd_or_mouse: bool) -> NodeOwnerDecision {
    if !phys.starts_with("rubylight-seat:") {
        return NodeOwnerDecision::LeaveHostUnchanged;
    }
    if is_kbd_or_mouse {
        return NodeOwnerDecision::RefuseRootOnly;
    }
    match vouched_account {
        Some(acct) if parse_managed_account(acct).is_ok() => NodeOwnerDecision::AssignSeat {
            account: acct.to_owned(),
            logind_seat: format!("seat-{acct}"),
        },
        _ => NodeOwnerDecision::RefuseRootOnly,
    }
}

pub fn vouch_filename(phys: &str) -> Result<String, PolicyError> {
    if !phys.starts_with("rubylight-seat:")
        || phys.len() > 63
        || !phys.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        return Err(PolicyError("invalid rubylight-seat phys stamp".into()));
    }
    Ok(phys.replace(':', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mounts::{DirProbe, build_seat_mount_plan};
    use std::path::PathBuf;

    #[test]
    fn seat_unit_enforces_netns_protect_proc_device_policy_and_common_only_s1_s4_s5() {
        let slice = render_user_slice_dropin(980, SliceLimits::default()).unwrap();
        assert!(slice.contains("MemoryMax=16384M") && slice.contains("TasksMax=4096"));

        let probe = DirProbe {
            path: PathBuf::from("/games/steam"),
            is_dir: true,
            is_symlink: false,
            owner_uid: 1000,
            fs_type: "ext4".into(),
            has_common: true,
            common_is_symlink: false,
            common_owner_uid: 1000,
        };
        let plan = build_seat_mount_plan(
            "001122334455",
            SeatSlot::new(1).unwrap(),
            1000,
            Path::new("/var/lib/rubylight-seats"),
            Path::new("/run/rubylight-seats/stage"),
            &[probe],
        )
        .unwrap();
        let unit = render_seat_service_dropin(
            "rl-seat-1",
            980,
            SeatSlot::new(1).unwrap(),
            &plan,
            Path::new("/run/rubylight/seats/rl-seat-1.env"),
            false,
        )
        .unwrap();

        // S1: dedicated netns + fail-closed prepare unit (no eBPF!).
        assert!(unit.contains("NetworkNamespacePath=/run/netns/rl-seat-1\n"));
        assert!(unit.contains("Requires=rubylight-seat-prepare@rl-seat-1.service\n"));
        assert!(!unit.contains("slice-guard"));
        // S5: ProtectProc=invisible + DevicePolicy=closed + renderD* only (never card* / modeset / snd).
        assert!(unit.contains("ProtectProc=invisible\n"));
        assert!(unit.contains("DevicePolicy=closed\n"));
        assert!(unit.contains("DeviceAllow=/dev/dri/renderD* rw\n"));
        assert!(!unit.contains("/dev/dri/card"));
        assert!(!unit.contains("nvidia-modeset"));
        assert!(!unit.contains("/dev/snd"));
        // S4: mounts only stage_common & stage_manifests, never raw owner steamapps.
        assert!(unit.contains("/common:/run/media/rubylight/"));
        assert!(!unit.contains("PAMName="));
    }

    #[test]
    fn node_owner_reads_phys_from_sysfs_devpath_not_env_s3() {
        let tmp = tempfile::tempdir().unwrap();
        let dev = tmp.path().join("devices/virtual/input/input9/event7/device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("phys"), "rubylight-seat:001122334455:aa\n").unwrap();
        let phys = read_phys_from_sysfs(tmp.path(), "/devices/virtual/input/input9/event7").unwrap();
        assert_eq!(phys, "rubylight-seat:001122334455:aa");
        assert_eq!(
            decide_node_owner(&phys, Some("rl-seat-1"), false),
            NodeOwnerDecision::AssignSeat {
                account: "rl-seat-1".into(),
                logind_seat: "seat-rl-seat-1".into(),
            }
        );
        assert_eq!(decide_node_owner(&phys, None, false), NodeOwnerDecision::RefuseRootOnly);
        assert_eq!(decide_node_owner(&phys, Some("rl-seat-1"), true), NodeOwnerDecision::RefuseRootOnly);

        // HID_PHYS fallback in uevent for hidraw nodes.
        let hid = tmp.path().join("devices/virtual/misc/uhid/0003:054C:0CE6.0001/hidraw/hidraw2/device");
        fs::create_dir_all(&hid).unwrap();
        fs::write(hid.join("uevent"), "HID_PHYS=rubylight-seat:001122334455:bb\n").unwrap();
        assert_eq!(
            read_phys_from_sysfs(tmp.path(), "/devices/virtual/misc/uhid/0003:054C:0CE6.0001/hidraw/hidraw2").as_deref(),
            Some("rubylight-seat:001122334455:bb")
        );
        // Traversal rejected.
        assert!(read_phys_from_sysfs(tmp.path(), "/../../etc/passwd").is_none());
    }

    #[test]
    fn cuse_and_polkit_policies() {
        assert!(cuse_key_bit_allowed(0x130) && !cuse_key_bit_allowed(30) && !cuse_key_bit_allowed(99));
        assert!(cuse_abs_bit_allowed(0x00) && !cuse_abs_bit_allowed(0x35));
        assert!(validate_cuse_node(true, 0, 0, 0o020_600).is_ok());
        assert!(validate_cuse_node(true, 0, 0, 0o020_666).is_err());
        assert!(render_polkit_rule().contains("polkit.Result.NO"));
    }
}
