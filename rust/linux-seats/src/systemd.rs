//! Thin OS and systemd adapter for `rubylight-seats` (Slice 2).
//!
//! Invokes absolute system tools with argv arrays (zero shell interpolation), verifies
//! GECOS markers before modifying or deleting accounts, enforces read-only idmapped
//! mounts, and attaches fail-closed cgroup v2 BPF rules to `user-<uid>.slice`.

use crate::cleanup::{CleanupAction, SeatPaths, apply_fs_cleanup, plan_crash_recovery, plan_seat_stop, plan_uninstall};
use crate::model::{
    CompositorPref, Ledger, PolicyError, SEAT_GROUPS, SeatContractEnv, SeatRecord, SeatSlot,
    SeatState, expected_gecos, is_trust_copy_file_allowed, parse_managed_account,
    validate_owner_uid, validate_seat_id, verify_managed_account_record,
};
use crate::mounts::{
    DirProbe, build_seat_mount_plan, mountinfo_line_is_ro_hardened, parse_libraryfolders_vdf,
};
use crate::network::{SeatNetworkPolicy, linux_bpf};
use crate::units::{
    NodeOwnerDecision, SliceLimits, decide_node_owner, render_seat_service_dropin,
    render_user_slice_dropin, validate_cuse_node, vouch_filename,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Result of one `doctor` diagnostic check.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// Loads `/etc/passwd` line for `account` and returns `(uid, gid, gecos, home)`.
pub fn lookup_passwd_entry(passwd_path: &Path, account: &str) -> io::Result<Option<(u32, u32, String, PathBuf)>> {
    let text = fs::read_to_string(passwd_path)?;
    for line in text.lines() {
        let mut fields = line.split(':');
        let Some(name) = fields.next() else { continue };
        if name != account {
            continue;
        }
        let _pw = fields.next();
        let uid: u32 = fields.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "malformed uid in passwd")
        })?;
        let gid: u32 = fields.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "malformed gid in passwd")
        })?;
        let gecos = fields.next().unwrap_or("").to_owned();
        let home = PathBuf::from(fields.next().unwrap_or("/nonexistent"));
        return Ok(Some((uid, gid, gecos, home)));
    }
    Ok(None)
}

/// Loads or initializes the root-owned ledger at `<state_dir>/ledger.json`.
pub fn load_ledger(paths: &SeatPaths) -> io::Result<Ledger> {
    let path = paths.state_dir.join("ledger.json");
    let data = fs::read(&path)?;
    serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Writes the ledger atomically (`0600 root:root`).
pub fn save_ledger(paths: &SeatPaths, ledger: &Ledger) -> io::Result<()> {
    fs::create_dir_all(&paths.state_dir)?;
    fs::set_permissions(&paths.state_dir, fs::Permissions::from_mode(0o700))?;
    let tmp = paths.state_dir.join("ledger.json.tmp");
    let dst = paths.state_dir.join("ledger.json");
    let bytes = serde_json::to_vec_pretty(ledger).map_err(io::Error::other)?;
    write_private_file(&tmp, &bytes, 0o600)?;
    fs::rename(&tmp, &dst)?;
    Ok(())
}

/// Writes a regular file with `O_NOFOLLOW` and explicit mode.
pub fn write_private_file(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(mode)
        .open(path)?;
    file.write_all(bytes)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    Ok(())
}

/// Generates 32 random bytes from `/dev/urandom` as 64 lowercase hex chars.
pub fn random_hex_32() -> io::Result<String> {
    let mut buf = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut buf)?;
    let mut out = String::with_capacity(64);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Records the single owner UID in root-only `<state_dir>/owner` and initializes the ledger.
pub fn enable_owner(paths: &SeatPaths, owner_name: &str) -> Result<Ledger, PolicyError> {
    let (uid, _, _, _) = lookup_passwd_entry(Path::new("/etc/passwd"), owner_name)
        .map_err(|e| PolicyError(format!("read /etc/passwd: {e}")))?
        .ok_or_else(|| PolicyError(format!("owner account {owner_name} not found")))?;
    validate_owner_uid(uid)?;
    let owner_file = paths.state_dir.join("owner");
    write_private_file(&owner_file, format!("{uid}\n").as_bytes(), 0o600)
        .map_err(|e| PolicyError(format!("write owner file: {e}")))?;
    let ledger = match load_ledger(paths) {
        Ok(mut existing) => {
            existing.owner_uid = uid;
            existing
        }
        Err(_) => Ledger::new(uid)?,
    };
    save_ledger(paths, &ledger).map_err(|e| PolicyError(format!("save ledger: {e}")))?;
    Ok(ledger)
}

/// Creates a managed seat account `rl-seat-N` with `0700` home, exact GECOS marker,
/// and `render` group ONLY (no `input`, `video`, `audio`, `wheel`, `rubylight-games`).
pub fn create_seat(paths: &SeatPaths, display_name: &str) -> Result<SeatRecord, PolicyError> {
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let id = random_hex_32()
        .map_err(|e| PolicyError(format!("random seat id: {e}")))?[..12]
        .to_owned();
    let rec = ledger.add_seat(id.clone(), display_name.to_owned())?.clone();
    let seat_dir = paths.state_dir.join("seats").join(&rec.id);
    let seat_home = seat_dir.join("home");
    let seat_cfg = seat_dir.join("config");
    let trust_dir = paths.state_dir.join("trust").join(&rec.id);

    fs::create_dir_all(&seat_home).map_err(|e| PolicyError(format!("mkdir home: {e}")))?;
    fs::create_dir_all(&seat_cfg).map_err(|e| PolicyError(format!("mkdir config: {e}")))?;
    fs::create_dir_all(&trust_dir).map_err(|e| PolicyError(format!("mkdir trust: {e}")))?;

    let gecos = expected_gecos(&rec.id);
    ensure_managed_os_account(&rec.account, &gecos, &seat_home)?;
    let (uid, gid, actual_gecos, _) = lookup_passwd_entry(Path::new("/etc/passwd"), &rec.account)
        .map_err(|e| PolicyError(format!("lookup created account: {e}")))?
        .ok_or_else(|| PolicyError("created account missing from /etc/passwd".into()))?;
    verify_managed_account_record(&rec.account, &actual_gecos, &rec.id)?;

    // Seat home and config are strictly 0700 owned by seat user; trust dir is 0750 root:seat.
    chown_dir(&seat_home, uid, gid, 0o700)?;
    chown_dir(&seat_cfg, uid, gid, 0o700)?;
    chown_dir(&trust_dir, 0, gid, 0o750)?;

    let slot_rec = ledger
        .seats
        .iter_mut()
        .find(|s| s.id == rec.id)
        .expect("seat present");
    slot_rec.uid = Some(uid);
    let out = slot_rec.clone();
    save_ledger(paths, &ledger).map_err(|e| PolicyError(format!("save ledger: {e}")))?;
    Ok(out)
}

/// Ensures `rl-seat-N` exists with exact GECOS and `render` group (if group exists on system).
fn ensure_managed_os_account(account: &str, gecos: &str, home: &Path) -> Result<(), PolicyError> {
    parse_managed_account(account)?;
    if let Ok(Some((_, _, existing_gecos, _))) = lookup_passwd_entry(Path::new("/etc/passwd"), account) {
        if existing_gecos != gecos {
            return Err(PolicyError(format!(
                "refusing to reuse {account}: unexpected GECOS '{existing_gecos}'"
            )));
        }
        return Ok(());
    }
    let mut cmd = Command::new("/usr/bin/useradd");
    cmd.args([
        "--system",
        "--no-create-home",
        "--home-dir",
        home.to_str().ok_or_else(|| PolicyError("non-utf8 home".into()))?,
        "--shell",
        "/usr/sbin/nologin",
        "--comment",
        gecos,
    ]);
    // Add supplementary `render` group only if present in /etc/group.
    if fs::read_to_string("/etc/group")
        .map(|g| g.lines().any(|l| l.starts_with("render:")))
        .unwrap_or(false)
    {
        cmd.args(["--groups", &SEAT_GROUPS.join(",")]);
    }
    cmd.arg(account);
    run_checked(&mut cmd, "useradd")
}

/// Prepares `user-<uid>.slice` limits, seat contract env, service drop-in, and starts the seat unit.
pub fn start_seat(paths: &SeatPaths, seat_id: &str, bin_path: &Path) -> Result<(), PolicyError> {
    validate_seat_id(seat_id)?;
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let seat = ledger.can_start(seat_id)?.clone();
    let uid = seat
        .uid
        .ok_or_else(|| PolicyError("seat has no recorded uid".into()))?;
    let (actual_uid, _, gecos, _) = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)
        .map_err(|e| PolicyError(format!("lookup passwd: {e}")))?
        .ok_or_else(|| PolicyError("seat account missing".into()))?;
    if actual_uid != uid {
        return Err(PolicyError("seat uid drifted from ledger".into()));
    }
    verify_managed_account_record(&seat.account, &gecos, &seat.id)?;

    // 1. Write user-<uid>.slice resource limits (D2).
    let slice_conf = render_user_slice_dropin(uid, SliceLimits::default())?;
    write_private_file(&paths.slice_dropin_file(uid), slice_conf.as_bytes(), 0o644)
        .map_err(|e| PolicyError(format!("write slice drop-in: {e}")))?;

    // 2. Write root-only seat contract env with fresh per-start 32-byte pad token (D5, D6).
    let pad_token = random_hex_32().map_err(|e| PolicyError(format!("pad token: {e}")))?;
    let env_file = paths.seat_env_file(&seat.account);
    let contract = SeatContractEnv {
        seat_id: seat.id.clone(),
        account: seat.account.clone(),
        base_port: seat.slot.base_port(),
        config_dir: paths.state_dir.join("seats").join(&seat.id).join("config"),
        trust_dir: paths.state_dir.join("trust").join(&seat.id),
        pad_token,
        compositor_preference: CompositorPref::KwinWithGamescopeFallback,
    }
    .render()?;
    write_private_file(&env_file, contract.as_bytes(), 0o600)
        .map_err(|e| PolicyError(format!("write seat env: {e}")))?;

    // 3. Probe owner's Steam libraries (read-only plan, D1).
    let probes = probe_owner_steam_libraries(ledger.owner_uid);
    let plan = build_seat_mount_plan(
        &seat.id,
        seat.slot,
        ledger.owner_uid,
        &paths.state_dir,
        &paths.stage_dir,
        &probes,
    )?;
    for lib in &plan.libraries {
        fs::create_dir_all(&lib.stage_path)
            .map_err(|e| PolicyError(format!("mkdir stage: {e}")))?;
        for ov in &lib.private_overlays {
            fs::create_dir_all(&ov.host_private_dir)
                .map_err(|e| PolicyError(format!("mkdir private overlay: {e}")))?;
            let (_, gid, _, _) = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)
                .ok()
                .flatten()
                .unwrap_or((uid, uid, String::new(), PathBuf::new()));
            chown_dir(&ov.host_private_dir, uid, gid, 0o700)?;
        }
    }

    // 4. Stage strictly read-only Steam library mounts BEFORE systemd binds them into the seat.
    if !plan.libraries.is_empty() {
        run_mount_share(paths, &seat.id, uid)?;
    }

    // 5. Write service drop-in with fail-closed ExecStartPre=+ slice-guard & RO BindReadOnlyPaths (D1-D3).
    let unit_conf = render_seat_service_dropin(
        &seat.account,
        uid,
        seat.slot,
        &plan,
        bin_path,
        &env_file,
    )?;
    write_private_file(
        &paths.service_dropin_file(&seat.account),
        unit_conf.as_bytes(),
        0o644,
    )
    .map_err(|e| PolicyError(format!("write unit drop-in: {e}")))?;

    // 6. Reload systemd, start user-<uid>.slice first so cgroup exists, then start seat unit.
    run_checked(Command::new("/usr/bin/systemctl").arg("daemon-reload"), "systemctl daemon-reload")?;
    run_checked(
        Command::new("/usr/bin/systemctl").args(["start", &format!("user-{uid}.slice")]),
        "systemctl start slice",
    )?;
    run_checked(
        Command::new("/usr/bin/systemctl")
            .args(["start", &format!("rubylight-seat@{}.service", seat.account)]),
        "systemctl start seat",
    )?;

    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Running;
    }
    save_ledger(paths, &ledger).map_err(|e| PolicyError(format!("save ledger: {e}")))?;
    Ok(())
}

/// Fail-closed `ExecStartPre=+` helper: attaches cgroup v2 BPF isolation to `user-<uid>.slice` (D3).
pub fn run_slice_guard(uid: u32, slot_num: u8) -> Result<(), PolicyError> {
    let slot = SeatSlot::new(slot_num)?;
    let policy = SeatNetworkPolicy::for_seat(uid, slot);
    let cgroup_dir = PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice"));
    if !cgroup_dir.is_dir() {
        return Err(PolicyError(format!(
            "slice cgroup {} missing before seat start (refusing start)",
            cgroup_dir.display()
        )));
    }
    linux_bpf::attach_slice(&cgroup_dir, policy)
        .map_err(|e| PolicyError(format!("fail-closed slice BPF attach failed: {e}")))
}

/// Fail-closed `ExecStartPre=+` helper: creates strictly read-only staged mounts (D1).
/// Rejects symlinks (`O_NOFOLLOW`) and verifies `ro,nosuid,nodev` in `/proc/self/mountinfo`.
pub fn run_mount_share(paths: &SeatPaths, seat_id: &str, uid: u32) -> Result<(), PolicyError> {
    validate_seat_id(seat_id)?;
    let ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.id == seat_id && s.uid == Some(uid))
        .ok_or_else(|| PolicyError("seat/uid mismatch in mount-share".into()))?;
    let probes = probe_owner_steam_libraries(ledger.owner_uid);
    let plan = build_seat_mount_plan(
        &seat.id,
        seat.slot,
        ledger.owner_uid,
        &paths.state_dir,
        &paths.stage_dir,
        &probes,
    )?;
    for lib in &plan.libraries {
        // Re-verify O_NOFOLLOW right before mounting (TOCTOU defense).
        let meta = fs::symlink_metadata(&lib.source_steamapps)
            .map_err(|e| PolicyError(format!("stat source steamapps: {e}")))?;
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != ledger.owner_uid {
            return Err(PolicyError("source steamapps failed O_NOFOLLOW/owner re-check".into()));
        }
        fs::create_dir_all(&lib.stage_path)
            .map_err(|e| PolicyError(format!("mkdir stage: {e}")))?;
        let idmap_opt = format!("X-mount.idmap=b:{}:{}:1", ledger.owner_uid, uid);
        let src = lib.source_steamapps.to_string_lossy().into_owned();
        let dst = lib.stage_path.to_string_lossy().into_owned();
        // Attempt idmapped read-only bind mount; fall back to plain read-only bind mount if
        // kernel/container disallows idmap while strictly preserving ro,nosuid,nodev.
        let idmap_res = run_checked(
            Command::new("/usr/bin/mount").args(["--bind", "-o", &idmap_opt, &src, &dst]),
            "mount idmap",
        );
        if idmap_res.is_err() {
            run_checked(
                Command::new("/usr/bin/mount").args(["--bind", &src, &dst]),
                "mount bind",
            )?;
        }
        run_checked(
            Command::new("/usr/bin/mount").args(["-o", "remount,bind,ro,nosuid,nodev", &dst]),
            "mount remount ro,nosuid,nodev",
        )?;
        // Verify /proc/self/mountinfo actually reports ro,nosuid,nodev (fail-closed!).
        let mountinfo = fs::read_to_string("/proc/self/mountinfo")
            .map_err(|e| PolicyError(format!("read mountinfo: {e}")))?;
        let verified = mountinfo
            .lines()
            .any(|line| mountinfo_line_is_ro_hardened(line, &dst));
        if !verified {
            let _ = Command::new("/usr/bin/umount").args(["-l", &dst]).status();
            return Err(PolicyError(format!(
                "mount at {dst} failed ro,nosuid,nodev verification"
            )));
        }
    }
    Ok(())
}

/// Stops a seat and executes deterministic cleanup (`plan_seat_stop`).
pub fn stop_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.id == seat_id)
        .ok_or_else(|| PolicyError(format!("unknown seat {seat_id}")))?
        .clone();
    let uid = seat.uid.unwrap_or(0);
    let actions = plan_seat_stop(paths, &seat.id, &seat.account, uid);
    execute_cleanup_actions(&actions)?;
    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Stopped;
    }
    save_ledger(paths, &ledger).map_err(|e| PolicyError(format!("save ledger: {e}")))?;
    Ok(())
}

/// Runs crash-recovery cleanup or full uninstall cleanup (D5).
pub fn run_cleanup(paths: &SeatPaths, uninstall: bool) -> Result<(), PolicyError> {
    let ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let actions = if uninstall {
        let mut gecos_list = Vec::new();
        for seat in &ledger.seats {
            if let Ok(Some((_, _, gecos, _))) =
                lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)
            {
                gecos_list.push((seat.account.clone(), gecos));
            }
        }
        plan_uninstall(paths, &ledger, &gecos_list)?
    } else {
        plan_crash_recovery(paths, &ledger, &[])
    };
    execute_cleanup_actions(&actions)
}

/// Executes `CleanupAction` items (used inside throw-away container / real installed host).
pub fn execute_cleanup_actions(actions: &[CleanupAction]) -> Result<(), PolicyError> {
    apply_fs_cleanup(actions).map_err(|e| PolicyError(format!("fs cleanup: {e}")))?;
    for action in actions {
        match action {
            CleanupAction::StopUnit(unit) => {
                let _ = Command::new("/usr/bin/systemctl")
                    .args(["stop", unit])
                    .status();
            }
            CleanupAction::TerminateUser(account) => {
                parse_managed_account(account)?;
                let _ = Command::new("/usr/bin/loginctl")
                    .args(["terminate-user", account])
                    .status();
            }
            CleanupAction::DetachSliceBpf { uid } => {
                let cg = PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice"));
                let _ = linux_bpf::detach_slice(&cg);
            }
            CleanupAction::UnmountTree(dir) => {
                if dir.is_dir()
                    && let Ok(entries) = fs::read_dir(dir)
                {
                    for entry in entries.flatten() {
                        let _ = Command::new("/usr/bin/umount")
                            .args(["-l", &entry.path().to_string_lossy()])
                            .status();
                    }
                    let _ = fs::remove_dir_all(dir);
                }
            }
            CleanupAction::DeleteManagedUser { account, seat_id } => {
                if let Ok(Some((_, _, gecos, _))) =
                    lookup_passwd_entry(Path::new("/etc/passwd"), account)
                {
                    verify_managed_account_record(account, &gecos, seat_id)?;
                    let _ = Command::new("/usr/bin/userdel").arg(account).status();
                }
            }
            CleanupAction::DaemonReload => {
                let _ = Command::new("/usr/bin/systemctl").arg("daemon-reload").status();
            }
            CleanupAction::ReloadUdevInputHidraw => {
                if Path::new("/usr/bin/udevadm").is_file() {
                    let _ = Command::new("/usr/bin/udevadm")
                        .args(["control", "--reload"])
                        .status();
                }
            }
            CleanupAction::RemoveFileIfExists(_) | CleanupAction::RemoveDirTreeIfExists(_) => {}
        }
    }
    Ok(())
}

/// Evaluates udev `node-owner` for `IMPORT{program}` using root-only `vouched/` records (D5).
pub fn run_node_owner(paths: &SeatPaths, phys: &str, is_kbd_or_mouse: bool) -> String {
    let vouched = vouch_filename(phys)
        .ok()
        .and_then(|name| {
            let p = paths.vouched_dir().join(name);
            let meta = fs::symlink_metadata(&p).ok()?;
            if meta.file_type().is_symlink() || meta.uid() != 0 {
                return None;
            }
            fs::read_to_string(&p).ok().map(|s| s.trim().to_owned())
        });
    match decide_node_owner(phys, vouched.as_deref(), is_kbd_or_mouse) {
        NodeOwnerDecision::AssignSeat {
            account,
            logind_seat,
        } => format!("RL_SEAT_USER={account}\nRL_SEAT={logind_seat}\n"),
        NodeOwnerDecision::RefuseRootOnly => "RL_SEAT_REFUSED=1\n".to_owned(),
        NodeOwnerDecision::LeaveHostUnchanged => String::new(),
    }
}

/// Safely copies a single allowlisted trust file with `O_NOFOLLOW`, `nlink == 1`, and size cap.
pub fn copy_trust_file(src_dir: &Path, dst_dir: &Path, file_name: &str, owner_uid: u32) -> Result<(), PolicyError> {
    if !is_trust_copy_file_allowed(file_name) {
        return Err(PolicyError(format!("file {file_name} forbidden in trust copy")));
    }
    let src = src_dir.join(file_name);
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&src)
        .map_err(|e| PolicyError(format!("open trust src {file_name}: {e}")))?;
    let meta = f
        .metadata()
        .map_err(|e| PolicyError(format!("stat trust src: {e}")))?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner_uid || meta.len() > crate::model::MAX_TRUST_FILE_BYTES {
        return Err(PolicyError(format!(
            "trust src {file_name} failed regular-file/nlink/owner/size check"
        )));
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    f.read_to_end(&mut data)
        .map_err(|e| PolicyError(format!("read trust src: {e}")))?;
    write_private_file(&dst_dir.join(file_name), &data, 0o640)
        .map_err(|e| PolicyError(format!("write trust dst: {e}")))
}

/// Checks `/dev/cuse`, systemd, cgroup v2, and owner record for `rubylight-seats doctor`.
pub fn run_doctor(paths: &SeatPaths) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    let cuse_res = fs::symlink_metadata("/dev/cuse").map_err(|e| e.to_string()).and_then(|m| {
        validate_cuse_node(m.file_type().is_char_device(), m.uid(), m.gid(), m.mode())
            .map_err(|e| e.0)
    });
    checks.push(DoctorCheck {
        id: "cuse_node",
        ok: cuse_res.is_ok(),
        detail: cuse_res.err().unwrap_or_else(|| "/dev/cuse is char root:root 0600".into()),
    });
    let cg2 = Path::new("/sys/fs/cgroup/cgroup.controllers").is_file();
    checks.push(DoctorCheck {
        id: "cgroup_v2",
        ok: cg2,
        detail: if cg2 { "unified cgroup v2 active" } else { "cgroup v2 missing" }.into(),
    });
    let owner_ok = paths.state_dir.join("owner").is_file();
    checks.push(DoctorCheck {
        id: "owner_recorded",
        ok: owner_ok,
        detail: if owner_ok { "owner uid recorded" } else { "run rubylight-seats enable --owner <user>" }.into(),
    });
    checks
}

/// Probes the owner's `libraryfolders.vdf` paths with `O_NOFOLLOW`.
fn probe_owner_steam_libraries(owner_uid: u32) -> Vec<DirProbe> {
    let Ok(passwd) = fs::read_to_string("/etc/passwd") else {
        return Vec::new();
    };
    let home = passwd.lines().find_map(|line| {
        let mut f = line.split(':');
        let _name = f.next()?;
        let _pw = f.next()?;
        let uid: u32 = f.next()?.parse().ok()?;
        let _gid = f.next()?;
        let _gecos = f.next()?;
        let dir = f.next()?;
        (uid == owner_uid).then(|| PathBuf::from(dir))
    });
    let Some(home) = home else {
        return Vec::new();
    };
    let vdf_path = home.join(".local/share/Steam/config/libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(&vdf_path) else {
        return Vec::new();
    };
    let Ok(paths) = parse_libraryfolders_vdf(&text) else {
        return Vec::new();
    };
    paths
        .into_iter()
        .filter_map(|p| {
            let root_meta = fs::symlink_metadata(&p).ok()?;
            let sa = p.join("steamapps");
            let sa_meta = fs::symlink_metadata(&sa).ok();
            let fs_type = detect_fs_type(&p).unwrap_or_else(|| "unknown".into());
            let mut existing_subdirs = std::collections::BTreeSet::new();
            for sub in ["compatdata", "shadercache", "downloading", "temp"] {
                if fs::symlink_metadata(sa.join(sub))
                    .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                {
                    existing_subdirs.insert(sub.to_owned());
                }
            }
            Some(DirProbe {
                path: p,
                is_dir: root_meta.is_dir(),
                is_symlink: root_meta.file_type().is_symlink(),
                owner_uid: root_meta.uid(),
                fs_type,
                has_steamapps: sa_meta.as_ref().is_some_and(|m| m.is_dir()),
                steamapps_is_symlink: sa_meta
                    .as_ref()
                    .is_some_and(|m| m.file_type().is_symlink()),
                steamapps_owner_uid: sa_meta.as_ref().map_or(u32::MAX, |m| m.uid()),
                existing_subdirs,
            })
        })
        .collect()
}

fn detect_fs_type(path: &Path) -> Option<String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let target = path.to_string_lossy();
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.lines() {
        let Some((pre, post)) = line.split_once(" - ") else {
            continue;
        };
        let mnt = pre.split_whitespace().nth(4)?;
        let fstype = post.split_whitespace().next()?;
        if (target == mnt || target.starts_with(&format!("{mnt}/")) || mnt == "/")
            && best.as_ref().is_none_or(|(len, _)| mnt.len() > *len)
        {
            best = Some((mnt.len(), fstype.to_owned()));
        }
    }
    best.map(|(_, fs)| fs)
}

#[allow(unsafe_code)]
fn chown_dir(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<(), PolicyError> {
    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| PolicyError("interior nul in path".into()))?;
    // SAFETY: `cpath` is a valid NUL-terminated path; `lchown` does not follow symlinks.
    let rc = unsafe { libc::lchown(cpath.as_ptr(), uid, gid) };
    if rc != 0 {
        return Err(PolicyError(format!(
            "lchown {} failed: {}",
            path.display(),
            io::Error::last_os_error()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| PolicyError(format!("chmod {}: {e}", path.display())))
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<(), PolicyError> {
    let out = cmd
        .output()
        .map_err(|e| PolicyError(format!("{label}: {e}")))?;
    if !out.status.success() {
        return Err(PolicyError(format!(
            "{label} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn trust_copy_rejects_symlinks_hardlinks_and_secrets_d6() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();

        let uid = fs::metadata(&src).unwrap().uid();
        // Secret filename refused even if present.
        fs::write(src.join("key.pem"), b"secret").unwrap();
        assert!(copy_trust_file(&src, &dst, "key.pem", uid).is_err());

        // Symlink refused via O_NOFOLLOW.
        fs::write(src.join("real.json"), b"{}").unwrap();
        symlink(src.join("real.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid).is_err());

        // Hardlink (nlink == 2) refused.
        fs::remove_file(src.join("assigned-clients.json")).unwrap();
        fs::write(src.join("seat-defaults.json"), b"{}").unwrap();
        fs::hard_link(src.join("seat-defaults.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid).is_err());

        // Plain regular file succeeds with mode 0640.
        fs::remove_file(src.join("seat-defaults.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid).is_ok());
        let mode = fs::metadata(dst.join("assigned-clients.json")).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    #[test]
    fn node_owner_reads_only_root_vouched_files_and_refuses_symlinks_d5() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = SeatPaths {
            state_dir: tmp.path().join("var"),
            run_dir: tmp.path().join("run"),
            stage_dir: tmp.path().join("stage"),
            systemd_run_dir: tmp.path().join("systemd"),
        };
        fs::create_dir_all(paths.vouched_dir()).unwrap();
        let phys = "rubylight-seat:001122334455:abcd";
        // Missing vouch record -> refused!
        assert_eq!(run_node_owner(&paths, phys, false), "RL_SEAT_REFUSED=1\n");
        // Non-root user writing a vouch file -> refused!
        let fname = vouch_filename(phys).unwrap();
        fs::write(paths.vouched_dir().join(&fname), b"rl-seat-1\n").unwrap();
        if fs::metadata(paths.vouched_dir().join(&fname)).unwrap().uid() != 0 {
            assert_eq!(run_node_owner(&paths, phys, false), "RL_SEAT_REFUSED=1\n");
        }
    }
}
