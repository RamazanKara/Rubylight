//! Systemd slice/unit generators (D2), Polkit lockdown (D4), udev `node-owner` & CUSE
//! gamepad-only allowlist policy (D5).

use crate::model::{PolicyError, SeatSlot, parse_managed_account};
use crate::mounts::SeatMountPlan;
use std::path::Path;

/// Resource guardrails applied directly to `user-<seat-uid>.slice` (D2).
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

/// Renders `/run/systemd/system/user-<uid>.slice.d/50-rubylight-seat.conf` (D2).
/// Covers ALL processes of the seat UID, closing the `session-N.scope`/`user@.service` gap.
pub fn render_user_slice_dropin(uid: u32, limits: SliceLimits) -> Result<String, PolicyError> {
    if limits.memory_high_mib == 0
        || limits.memory_max_mib < limits.memory_high_mib
        || limits.tasks_max < 64
    {
        return Err(PolicyError("invalid slice limits".into()));
    }
    Ok(format!(
        concat!(
            "# Managed by rubylight-seats for seat uid {uid}.\n",
            "[Slice]\n",
            "MemoryAccounting=yes\n",
            "MemoryHigh={high}M\n",
            "MemoryMax={max}M\n",
            "TasksAccounting=yes\n",
            "TasksMax={tasks}\n",
        ),
        uid = uid,
        high = limits.memory_high_mib,
        max = limits.memory_max_mib,
        tasks = limits.tasks_max,
    ))
}

/// Renders the hardened drop-in for `rubylight-seat@<user>.service` (D1, D2, D3, D4).
/// Key invariants:
/// - `Slice=user-<uid>.slice` binds the unit into the limited & BPF-guarded slice.
/// - NO `PAMName=login` (prevents `pam_systemd` spawning an unconfined `user@.service`).
/// - `ExecStartPre=+` (fail-closed, NO leading `-`) attaches slice BPF BEFORE seat processes run.
/// - `PrivateTmp=yes`, `PrivateIPC=yes`, `TemporaryFileSystem=/dev/shm:mode=1777,size=512M`,
///   `ProtectHome=tmpfs`, private `/run/media`, and strictly read-only `BindReadOnlyPaths=` for
///   shared Steam libraries.
pub fn render_seat_service_dropin(
    account: &str,
    uid: u32,
    slot: SeatSlot,
    plan: &SeatMountPlan,
    bin_path: &Path,
    env_file: &Path,
) -> Result<String, PolicyError> {
    let parsed = parse_managed_account(account)?;
    if parsed != slot {
        return Err(PolicyError("account/slot mismatch".into()));
    }
    let mut out = String::new();
    out.push_str("# Managed by rubylight-seats; regenerated on every seat start.\n[Service]\n");
    out.push_str(&format!("Slice=user-{uid}.slice\n"));
    out.push_str(&format!("EnvironmentFile={}\n", env_file.display()));
    out.push_str("PrivateTmp=yes\n");
    out.push_str("PrivateIPC=yes\n");
    out.push_str("TemporaryFileSystem=/dev/shm:mode=1777,size=512M\n");
    out.push_str("ProtectHome=tmpfs\n");
    out.push_str(&format!("BindPaths={}\n", plan.seat_home.display()));
    out.push_str("TemporaryFileSystem=/run/media:mode=0755\n");
    // Fail-closed ExecStartPre=+ (NO leading `-`): aborts start if slice BPF fails!
    out.push_str(&format!(
        "ExecStartPre=+{} slice-guard --uid {uid} --slot {}\n",
        bin_path.display(),
        slot.number()
    ));
    for lib in &plan.libraries {
        out.push_str(&format!(
            "BindReadOnlyPaths={}:{}\n",
            lib.stage_path.display(),
            lib.seat_target.display()
        ));
        for ov in &lib.private_overlays {
            out.push_str(&format!(
                "BindPaths={}:{}\n",
                ov.host_private_dir.display(),
                ov.seat_target.display()
            ));
        }
    }
    Ok(out)
}

/// Renders `/usr/share/polkit-1/rules.d/50-rubylight-seats.rules` (D4).
/// Explicitly denies managed seat accounts from calling privileged system bus actions.
pub fn render_polkit_rule() -> &'static str {
    concat!(
        "// Managed by rubylight-seats: deny system-level Polkit actions to managed seats (D4).\n",
        "polkit.addRule(function(action, subject) {\n",
        "    if (!/^rl-seat-[1-8]$/.test(subject.user)) {\n",
        "        return undefined;\n",
        "    }\n",
        "    var blocked = [\n",
        "        \"org.freedesktop.login1.\",\n",
        "        \"org.freedesktop.NetworkManager.\",\n",
        "        \"org.freedesktop.UDisks2.\",\n",
        "        \"org.freedesktop.UPower.\",\n",
        "        \"org.bluez.\",\n",
        "        \"org.freedesktop.systemd1.\"\n",
        "    ];\n",
        "    for (var i = 0; i < blocked.length; i++) {\n",
        "        if (action.id.indexOf(blocked[i]) === 0) {\n",
        "            return polkit.Result.NO;\n",
        "        }\n",
        "    }\n",
        "    return undefined;\n",
        "});\n",
    )
}

/// Input event types & codes for CUSE `/dev/uinput` gamepad-only allowlist (D5).
pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const EV_MSC: u16 = 0x04;
pub const EV_SW: u16 = 0x05;
pub const EV_LED: u16 = 0x11;
pub const EV_FF: u16 = 0x15;

/// Strict CUSE `/dev/uinput` capability filter (D5): allows ONLY gamepad capabilities.
/// Rejects every keyboard key (`KEY_A`, `KEY_SYSRQ`, ...), mouse button/axis (`BTN_LEFT`,
/// `REL_X`), touch/pen (`ABS_MT_*`, `ABS_PRESSURE`, `ABS_TILT_*`), switches, and LEDs with EPERM.
pub fn cuse_event_type_allowed(ev_type: u16) -> bool {
    matches!(ev_type, EV_SYN | EV_KEY | EV_ABS | EV_MSC | EV_FF)
}

pub fn cuse_key_bit_allowed(code: u16) -> bool {
    // BTN_JOYSTICK..=BTN_DEAD (0x120..=0x12f), BTN_GAMEPAD..=BTN_THUMBR (0x130..=0x13f),
    // BTN_DPAD_UP..=BTN_DPAD_RIGHT (0x220..=0x223), BTN_TRIGGER_HAPPY1..=40 (0x2c0..=0x2e7).
    matches!(code, 0x120..=0x13f | 0x220..=0x223 | 0x2c0..=0x2e7)
}

pub fn cuse_abs_bit_allowed(code: u16) -> bool {
    // Standard joystick/gamepad axes (ABS_X..=ABS_HAT3Y: 0x00..=0x17).
    // Excludes ABS_PRESSURE (0x18), ABS_DISTANCE (0x19), ABS_TILT_* (0x1a/0x1b),
    // ABS_TOOL_WIDTH (0x1c), and all ABS_MT_* multitouch axes (0x2f..=0x3f).
    code <= 0x17
}

/// Validates `/dev/cuse` node metadata before enabling CUSE proxy (D5: fail-closed!).
pub fn validate_cuse_node(is_char_dev: bool, uid: u32, gid: u32, mode: u32) -> Result<(), PolicyError> {
    if !is_char_dev || uid != 0 || gid != 0 || (mode & 0o777) != 0o600 {
        return Err(PolicyError(format!(
            "refusing CUSE: /dev/cuse must be char device root:root 0600 (got char={is_char_dev} {uid}:{gid} {:04o})",
            mode & 0o777
        )));
    }
    Ok(())
}

/// udev `node-owner` decision for a virtual input/hidraw device (D5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeOwnerDecision {
    AssignSeat { account: String, logind_seat: String },
    RefuseRootOnly,
    LeaveHostUnchanged,
}

/// Decides ownership of a device node seen by `65-rubylight-seats.rules` (D5).
/// - Stamped (`rubylight-seat:*`) + vouched in root-only dir + NOT keyboard/mouse -> seat user `0600`.
/// - Stamped + NOT vouched (spoofed `phys`) -> `root:root 0600` (fail-closed!).
/// - Stamped + keyboard/mouse class -> `root:root 0600` (blocks emulated desktop keyboard/mouse!).
/// - Unstamped -> leave host owner/uaccess (udev rule strips world `other` bits via `MODE:=0660`).
pub fn decide_node_owner(
    phys: &str,
    vouched_account: Option<&str>,
    is_keyboard_or_mouse: bool,
) -> NodeOwnerDecision {
    if !phys.starts_with("rubylight-seat:") {
        return NodeOwnerDecision::LeaveHostUnchanged;
    }
    if is_keyboard_or_mouse {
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

/// Pre-vouch record key derived from `phys` BEFORE `UI_DEV_CREATE` (fixes D5 race).
pub fn vouch_filename(phys: &str) -> Result<String, PolicyError> {
    if !phys.starts_with("rubylight-seat:") || phys.len() > 63 {
        return Err(PolicyError("invalid rubylight-seat phys stamp".into()));
    }
    if !phys
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        return Err(PolicyError("unsafe char in phys stamp".into()));
    }
    Ok(phys.replace(':', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mounts::{DirProbe, build_seat_mount_plan};
    use std::path::PathBuf;

    #[test]
    fn slice_dropin_and_seat_unit_enforce_d2_d3_d4_invariants() {
        let slice = render_user_slice_dropin(980, SliceLimits::default()).unwrap();
        assert!(slice.contains("MemoryHigh=12288M"));
        assert!(slice.contains("MemoryMax=16384M"));
        assert!(slice.contains("TasksMax=4096"));

        let probe = DirProbe {
            path: PathBuf::from("/games/steam"),
            is_dir: true,
            is_symlink: false,
            owner_uid: 1000,
            fs_type: "ext4".into(),
            has_steamapps: true,
            steamapps_is_symlink: false,
            steamapps_owner_uid: 1000,
            existing_subdirs: std::collections::BTreeSet::new(),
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
            Path::new("/usr/libexec/rubylight/rubylight-seats"),
            Path::new("/run/rubylight/seats/rl-seat-1.env"),
        )
        .unwrap();

        // D2: slice membership + PrivateTmp + PrivateIPC + /dev/shm + ProtectHome + no PAMName=login.
        assert!(unit.contains("Slice=user-980.slice\n"));
        assert!(unit.contains("PrivateTmp=yes\n"));
        assert!(unit.contains("PrivateIPC=yes\n"));
        assert!(unit.contains("TemporaryFileSystem=/dev/shm:mode=1777,size=512M\n"));
        assert!(unit.contains("ProtectHome=tmpfs\n"));
        assert!(!unit.contains("PAMName="));
        // D3: fail-closed ExecStartPre=+ (NO leading `-`!).
        assert!(unit.contains("ExecStartPre=+/usr/libexec/rubylight/rubylight-seats slice-guard --uid 980 --slot 1\n"));
        assert!(!unit.contains("ExecStartPre=-"));
        assert!(!unit.contains("ExecStartPost"));
        // D1: read-only bind for Steam library.
        assert!(unit.contains("BindReadOnlyPaths=/run/rubylight-seats/stage/001122334455/"));
    }

    #[test]
    fn polkit_rule_denies_system_actions_for_managed_seats_d4() {
        let js = render_polkit_rule();
        assert!(js.contains("/^rl-seat-[1-8]$/"));
        assert!(js.contains("polkit.Result.NO"));
        for ns in [
            "org.freedesktop.login1.",
            "org.freedesktop.NetworkManager.",
            "org.freedesktop.UDisks2.",
            "org.freedesktop.UPower.",
            "org.bluez.",
            "org.freedesktop.systemd1.",
        ] {
            assert!(js.contains(ns));
        }
    }

    #[test]
    fn cuse_allowlist_and_node_check_block_keyboard_mouse_touch_and_bad_cuse_d5() {
        // Allowed gamepad bits.
        assert!(cuse_event_type_allowed(EV_SYN));
        assert!(cuse_event_type_allowed(EV_KEY));
        assert!(cuse_event_type_allowed(EV_ABS));
        assert!(cuse_event_type_allowed(EV_FF));
        assert!(cuse_key_bit_allowed(0x130)); // BTN_SOUTH
        assert!(cuse_key_bit_allowed(0x220)); // BTN_DPAD_UP
        assert!(cuse_abs_bit_allowed(0x00)); // ABS_X

        // Forbidden keyboard/mouse/touch/switch/LED bits -> EPERM.
        assert!(!cuse_event_type_allowed(EV_REL));
        assert!(!cuse_event_type_allowed(EV_SW));
        assert!(!cuse_event_type_allowed(EV_LED));
        assert!(!cuse_key_bit_allowed(30)); // KEY_A
        assert!(!cuse_key_bit_allowed(99)); // KEY_SYSRQ
        assert!(!cuse_key_bit_allowed(0x110)); // BTN_LEFT
        assert!(!cuse_abs_bit_allowed(0x18)); // ABS_PRESSURE
        assert!(!cuse_abs_bit_allowed(0x35)); // ABS_MT_POSITION_X

        // /dev/cuse must be char root:root 0600.
        assert!(validate_cuse_node(true, 0, 0, 0o020_600).is_ok());
        assert!(validate_cuse_node(true, 0, 0, 0o020_666).is_err());
        assert!(validate_cuse_node(true, 1000, 0, 0o020_600).is_err());
        assert!(validate_cuse_node(false, 0, 0, 0o100_600).is_err());
    }

    #[test]
    fn udev_node_owner_fails_closed_on_spoofed_phys_and_keyboard_nodes_d5() {
        let phys = "rubylight-seat:001122334455:deadbeef";
        assert!(vouch_filename(phys).is_ok());
        assert_eq!(
            decide_node_owner(phys, Some("rl-seat-1"), false),
            NodeOwnerDecision::AssignSeat {
                account: "rl-seat-1".into(),
                logind_seat: "seat-rl-seat-1".into(),
            }
        );
        // Spoofed phys with no vouch record -> root-only!
        assert_eq!(
            decide_node_owner(phys, None, false),
            NodeOwnerDecision::RefuseRootOnly
        );
        // Keyboard/mouse sub-device on a vouched pad -> root-only!
        assert_eq!(
            decide_node_owner(phys, Some("rl-seat-1"), true),
            NodeOwnerDecision::RefuseRootOnly
        );
        // Non-seat device stays with host (udev strips world bits).
        assert_eq!(
            decide_node_owner("usb-0000:01:00.0-1/input0", None, false),
            NodeOwnerDecision::LeaveHostUnchanged
        );
    }
}
