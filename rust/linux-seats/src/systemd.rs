//! Thin OS and systemd adapter for `rubylight-seats` (Slices 1–2, revised for S1–S6).
//!
//! Invokes absolute binaries with argv arrays (zero shell), keeps long-running daemon free of
//! `CAP_SYS_ADMIN`/`CAP_NET_ADMIN` via `rubylight-seat-prepare@.service`, mounts ONLY
//! `steamapps/common` + `appmanifest_*.acf` RO with atomic `open_tree`/`mount_setattr`/`move_mount`
//! (failing closed without idmap), and chgrps trust copies to seat GID.

use crate::cleanup::{
    CleanupAction, SeatPaths, plan_crash_recovery, plan_seat_delete, plan_seat_stop, plan_uninstall,
    remove_file_no_follow,
};
use crate::model::{
    CompositorPref, Ledger, MAX_TRUST_FILE_BYTES, PolicyError, SEAT_GROUPS, SeatContractEnv,
    SeatRecord, SeatSlot, SeatState, expected_gecos, is_trust_copy_file_allowed,
    parse_managed_account, validate_owner_uid, validate_seat_id, verify_managed_account_record,
};
use crate::mounts::{
    DirProbe, MAX_MANIFEST_BYTES, build_seat_mount_plan, is_safe_manifest_name, linux_idmap,
    mountinfo_line_is_ro_hardened, parse_libraryfolders_vdf,
};
use crate::network::{
    SeatNet, check_net_prereqs, find_tool, setup_seat_netns, teardown_seat_netns,
};
use crate::units::{
    NodeOwnerDecision, SliceLimits, decide_node_owner, read_phys_from_sysfs,
    render_seat_service_dropin, render_user_slice_dropin, validate_cuse_node, vouch_filename,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub fn lookup_passwd_entry(passwd_path: &Path, account: &str) -> io::Result<Option<(u32, u32, String, PathBuf)>> {
    let text = fs::read_to_string(passwd_path)?;
    for line in text.lines() {
        let mut f = line.split(':');
        if f.next() != Some(account) {
            continue;
        }
        let _pw = f.next();
        let uid: u32 = f.next().and_then(|s| s.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad uid"))?;
        let gid: u32 = f.next().and_then(|s| s.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad gid"))?;
        let gecos = f.next().unwrap_or("").to_owned();
        let home = PathBuf::from(f.next().unwrap_or("/nonexistent"));
        return Ok(Some((uid, gid, gecos, home)));
    }
    Ok(None)
}

pub fn lookup_owner_ids(owner_uid: u32) -> Option<(u32, PathBuf)> {
    let text = fs::read_to_string("/etc/passwd").ok()?;
    text.lines().find_map(|line| {
        let mut f = line.split(':');
        let (_name, _pw) = (f.next()?, f.next()?);
        let uid: u32 = f.next()?.parse().ok()?;
        let gid: u32 = f.next()?.parse().ok()?;
        let _gecos = f.next()?;
        let dir = f.next()?;
        (uid == owner_uid).then(|| (gid, PathBuf::from(dir)))
    })
}

pub fn load_ledger(paths: &SeatPaths) -> io::Result<Ledger> {
    let data = fs::read(paths.state_dir.join("ledger.json"))?;
    serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn save_ledger(paths: &SeatPaths, ledger: &Ledger) -> io::Result<()> {
    fs::create_dir_all(&paths.state_dir)?;
    // 0711: traverse-only for seat users to reach their own 0700 home / 0750 trust dir;
    // directory listing is denied and ledger.json/owner remain 0600 root:root.
    fs::set_permissions(&paths.state_dir, fs::Permissions::from_mode(0o711))?;
    let tmp = paths.state_dir.join("ledger.json.tmp");
    let dst = paths.state_dir.join("ledger.json");
    write_private_file(&tmp, &serde_json::to_vec_pretty(ledger).map_err(io::Error::other)?, 0o600)?;
    fs::rename(&tmp, &dst)
}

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
    file.sync_all()
}

pub fn random_hex_32() -> io::Result<String> {
    let mut buf = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn enable_owner(paths: &SeatPaths, owner_name: &str) -> Result<Ledger, PolicyError> {
    let (uid, _, _, _) = lookup_passwd_entry(Path::new("/etc/passwd"), owner_name)
        .map_err(|e| PolicyError(format!("read /etc/passwd: {e}")))?
        .ok_or_else(|| PolicyError(format!("owner account {owner_name} not found")))?;
    validate_owner_uid(uid)?;
    write_private_file(&paths.state_dir.join("owner"), format!("{uid}\n").as_bytes(), 0o600)
        .map_err(|e| PolicyError(format!("write owner file: {e}")))?;
    let ledger = match load_ledger(paths) {
        Ok(mut l) => { l.owner_uid = uid; l }
        Err(_) => Ledger::new(uid)?,
    };
    save_ledger(paths, &ledger).map_err(|e| PolicyError(format!("save ledger: {e}")))?;
    Ok(ledger)
}

pub fn create_seat(paths: &SeatPaths, display_name: &str) -> Result<SeatRecord, PolicyError> {
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let id = random_hex_32().map_err(|e| PolicyError(e.to_string()))?[..12].to_owned();
    let rec = ledger.add_seat(id, display_name.to_owned())?.clone();
    let home = paths.seat_data_dir(&rec.id).join("home");
    let cfg = paths.seat_data_dir(&rec.id).join("config");
    let trust = paths.seat_trust_dir(&rec.id);
    for d in [&home, &cfg, &trust] {
        fs::create_dir_all(d).map_err(|e| PolicyError(format!("mkdir {}: {e}", d.display())))?;
    }
    ensure_managed_os_account(&rec.account, &expected_gecos(&rec.id), &home)?;
    let (uid, gid, gecos, _) = lookup_passwd_entry(Path::new("/etc/passwd"), &rec.account)
        .map_err(|e| PolicyError(e.to_string()))?
        .ok_or_else(|| PolicyError("created account missing".into()))?;
    verify_managed_account_record(&rec.account, &gecos, &rec.id)?;
    chown_path(&home, uid, gid, 0o700)?;
    chown_path(&cfg, uid, gid, 0o700)?;
    chown_path(&trust, 0, gid, 0o750)?;
    let entry = ledger.seats.iter_mut().find(|s| s.id == rec.id).expect("present");
    entry.uid = Some(uid);
    let out = entry.clone();
    save_ledger(paths, &ledger).map_err(|e| PolicyError(e.to_string()))?;
    Ok(out)
}

fn ensure_managed_os_account(account: &str, gecos: &str, home: &Path) -> Result<(), PolicyError> {
    parse_managed_account(account)?;
    if let Ok(Some((_, _, existing, _))) = lookup_passwd_entry(Path::new("/etc/passwd"), account) {
        if existing != gecos {
            return Err(PolicyError(format!("refusing to reuse {account}: GECOS mismatch")));
        }
        return Ok(());
    }
    let mut cmd = Command::new("/usr/bin/useradd");
    cmd.args([
        "--system", "--no-create-home",
        "--home-dir", home.to_str().ok_or_else(|| PolicyError("non-utf8 home".into()))?,
        "--shell", "/usr/sbin/nologin",
        "--comment", gecos,
    ]);
    if fs::read_to_string("/etc/group").map(|g| g.lines().any(|l| l.starts_with("render:"))).unwrap_or(false) {
        cmd.args(["--groups", &SEAT_GROUPS.join(",")]);
    }
    cmd.arg(account);
    run_checked(&mut cmd, "useradd")
}

/// Queries systemd for which ledger seats currently have an active service unit (S3).
pub fn list_active_seat_units(ledger: &Ledger) -> Vec<String> {
    ledger
        .seats
        .iter()
        .map(|s| format!("rubylight-seat@{}.service", s.account))
        .filter(|unit| {
            Command::new("/usr/bin/systemctl")
                .args(["is-active", "--quiet", unit])
                .status()
                .is_ok_and(|st| st.success())
        })
        .collect()
}

fn active_seat_nets(ledger: &Ledger, include_slot: Option<SeatSlot>) -> Vec<SeatNet> {
    let active_units = list_active_seat_units(ledger);
    let mut slots: Vec<SeatSlot> = ledger
        .seats
        .iter()
        .filter(|s| active_units.contains(&format!("rubylight-seat@{}.service", s.account)))
        .map(|s| s.slot)
        .collect();
    if let Some(s) = include_slot && !slots.contains(&s) {
        slots.push(s);
    }
    slots.sort();
    slots.into_iter().map(SeatNet::for_slot).collect()
}

/// Writes non-secret env + slice/service drop-ins and starts the seat via systemd (S1, S4, S5).
/// The daemon needs NO `CAP_SYS_ADMIN` or `CAP_NET_ADMIN`; `rubylight-seat-prepare@.service`
/// creates the netns, nftables rules, and `0700` idmapped RO mounts fail-closed first!
pub fn start_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    validate_seat_id(seat_id)?;
    check_net_prereqs().map_err(PolicyError)?;
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(format!("load ledger: {e}")))?;
    let seat = ledger.can_start(seat_id)?.clone();
    let uid = seat.uid.ok_or_else(|| PolicyError("seat has no uid".into()))?;
    let (actual_uid, gid, gecos, _) = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)
        .map_err(|e| PolicyError(e.to_string()))?
        .ok_or_else(|| PolicyError("seat account missing".into()))?;
    if actual_uid != uid {
        return Err(PolicyError("seat uid drifted".into()));
    }
    verify_managed_account_record(&seat.account, &gecos, &seat.id)?;

    let slice_conf = render_user_slice_dropin(uid, SliceLimits::default())?;
    write_private_file(&paths.slice_dropin_file(uid), slice_conf.as_bytes(), 0o644)
        .map_err(|e| PolicyError(e.to_string()))?;

    // S2: NO pad token or secret in env file!
    let env_file = paths.seat_env_file(&seat.account);
    let contract = SeatContractEnv {
        seat_id: seat.id.clone(),
        account: seat.account.clone(),
        base_port: seat.slot.base_port(),
        config_dir: paths.seat_data_dir(&seat.id).join("config"),
        trust_dir: paths.seat_trust_dir(&seat.id),
        compositor_preference: CompositorPref::KwinWithGamescopeFallback,
    }
    .render()?;
    write_private_file(&env_file, contract.as_bytes(), 0o600)
        .map_err(|e| PolicyError(e.to_string()))?;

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
        for (_, priv_dir, _) in &lib.private_dirs {
            fs::create_dir_all(priv_dir).map_err(|e| PolicyError(e.to_string()))?;
            chown_path(priv_dir, uid, gid, 0o700)?;
        }
    }

    let nvidia = Path::new("/dev/nvidiactl").exists();
    let unit_conf = render_seat_service_dropin(&seat.account, uid, seat.slot, &plan, &env_file, nvidia)?;
    write_private_file(&paths.service_dropin_file(&seat.account), unit_conf.as_bytes(), 0o644)
        .map_err(|e| PolicyError(e.to_string()))?;

    run_checked(Command::new("/usr/bin/systemctl").arg("daemon-reload"), "daemon-reload")?;
    run_checked(Command::new("/usr/bin/systemctl").args(["start", &format!("user-{uid}.slice")]), "start slice")?;
    let start_res = run_checked(
        Command::new("/usr/bin/systemctl").args(["start", &format!("rubylight-seat@{}.service", seat.account)]),
        "start seat",
    );
    if let Err(err) = start_res {
        // S1: roll back drop-ins/env/stages/netns on start failure.
        let _ = execute_cleanup_actions(paths, &ledger, &plan_seat_stop(paths, &seat.id, &seat.account, seat.slot, uid));
        return Err(err);
    }

    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Running;
    }
    save_ledger(paths, &ledger).map_err(|e| PolicyError(e.to_string()))
}

/// Runs inside `rubylight-seat-prepare@<user>.service` (short-lived, `CAP_SYS_ADMIN` + `CAP_NET_ADMIN`).
/// Sets up per-seat netns + `inet rubylight_seats` nftables AND `0700` atomic idmapped RO mounts (S1, S4).
pub fn run_prepare(paths: &SeatPaths, account: &str) -> Result<(), PolicyError> {
    let slot = parse_managed_account(account)?;
    let ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.account == account && s.slot == slot)
        .ok_or_else(|| PolicyError(format!("unknown seat account {account}")))?;
    let (uid, gid, gecos, _) = lookup_passwd_entry(Path::new("/etc/passwd"), account)
        .map_err(|e| PolicyError(e.to_string()))?
        .ok_or_else(|| PolicyError("seat account missing".into()))?;
    verify_managed_account_record(account, &gecos, &seat.id)?;
    let (owner_gid, _) = lookup_owner_ids(ledger.owner_uid)
        .ok_or_else(|| PolicyError("owner passwd entry missing".into()))?;

    // 1. S1: create per-seat netns + veth + `inet rubylight_seats` (fails closed if nft/ip missing).
    let nets = active_seat_nets(&ledger, Some(slot));
    setup_seat_netns(SeatNet::for_slot(slot), &nets)?;

    // 2. S4: create 0700 root:root stage dir, copy RO appmanifest_*.acf, and atomically
    //    idmap-mount ONLY `steamapps/common` (fails closed if idmap unsupported!).
    let res = (|| -> Result<(), PolicyError> {
        let probes = probe_owner_steam_libraries(ledger.owner_uid);
        let plan = build_seat_mount_plan(
            &seat.id,
            slot,
            ledger.owner_uid,
            &paths.state_dir,
            &paths.stage_dir,
            &probes,
        )?;
        if let Some(parent) = paths.stage_dir.parent() {
            fs::create_dir_all(parent).map_err(|e| PolicyError(e.to_string()))?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|e| PolicyError(e.to_string()))?;
        }
        fs::create_dir_all(&paths.stage_dir).map_err(|e| PolicyError(e.to_string()))?;
        fs::set_permissions(&paths.stage_dir, fs::Permissions::from_mode(0o700)).map_err(|e| PolicyError(e.to_string()))?;

        for lib in &plan.libraries {
            fs::create_dir_all(&lib.stage_common).map_err(|e| PolicyError(e.to_string()))?;
            fs::create_dir_all(&lib.stage_manifests).map_err(|e| PolicyError(e.to_string()))?;
            // Create empty mountpoint subdirs in stage_manifests (never owner's compatdata!).
            for sub in ["common", "compatdata", "shadercache", "downloading", "temp"] {
                fs::create_dir_all(lib.stage_manifests.join(sub)).map_err(|e| PolicyError(e.to_string()))?;
            }
            // Copy ONLY verified regular owner-owned appmanifest_*.acf files (read-only 0444).
            copy_steam_manifests(&lib.source_steamapps, &lib.stage_manifests, ledger.owner_uid)?;
            // Atomic open_tree + mount_setattr(RDONLY|IDMAP|NOSUID|NODEV) + move_mount (S4).
            linux_idmap::mount_ro_idmapped(
                &lib.source_common,
                &lib.stage_common,
                ledger.owner_uid,
                owner_gid,
                uid,
                gid,
            )
            .map_err(|e| PolicyError(format!("idmapped RO mount failed (fail-closed): {e}")))?;

            let dst_str = lib.stage_common.to_string_lossy();
            let mi = fs::read_to_string("/proc/self/mountinfo").map_err(|e| PolicyError(e.to_string()))?;
            if !mi.lines().any(|l| mountinfo_line_is_ro_hardened(l, &dst_str)) {
                let _ = unmount_path(&lib.stage_common);
                return Err(PolicyError("mountinfo verification failed for stage_common".into()));
            }
        }
        Ok(())
    })();

    if res.is_err() {
        let _ = unmount_stage_tree(&paths.seat_stage_dir(&seat.id));
        let remaining = active_seat_nets(&ledger, None);
        let _ = teardown_seat_netns(slot, &remaining);
    }
    res
}

/// Invoked by `rubylight-seat@.service` `ExecStopPost=-+` after a crash or stop (S3).
/// Stops `rubylight-seat-prepare@<user>.service` so `teardown` runs in PID 1's real mount/netns.
pub fn run_seat_reap(account: &str) -> Result<(), PolicyError> {
    parse_managed_account(account)?;
    let _ = Command::new("/usr/bin/systemctl")
        .args(["stop", "--no-block", &format!("rubylight-seat-prepare@{account}.service")])
        .status();
    Ok(())
}

/// Runs on `rubylight-seat-prepare@.service` stop in PID 1's real mount & network namespaces (S3).
pub fn run_teardown(paths: &SeatPaths, account: &str) -> Result<(), PolicyError> {
    let slot = parse_managed_account(account)?;
    let ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    if let Some(seat) = ledger.seats.iter().find(|s| s.account == account) {
        let _ = unmount_stage_tree(&paths.seat_stage_dir(&seat.id));
        if let Some(uid) = seat.uid {
            let _ = Command::new("/usr/bin/systemctl").args(["stop", &format!("user-{uid}.slice")]).status();
        }
    }
    let remaining: Vec<SeatNet> = active_seat_nets(&ledger, None)
        .into_iter()
        .filter(|n| n.slot != slot)
        .collect();
    teardown_seat_netns(slot, &remaining)
}

pub fn stop_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    let seat = ledger.seats.iter().find(|s| s.id == seat_id).ok_or_else(|| PolicyError("unknown seat".into()))?.clone();
    let actions = plan_seat_stop(paths, &seat.id, &seat.account, seat.slot, seat.uid.unwrap_or(0));
    execute_cleanup_actions(paths, &ledger, &actions)?;
    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Stopped;
    }
    save_ledger(paths, &ledger).map_err(|e| PolicyError(e.to_string()))
}

/// Deletes a single managed seat cleanly while leaving other seats untouched (S3).
pub fn delete_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    let mut ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    let seat = ledger.seats.iter().find(|s| s.id == seat_id).ok_or_else(|| PolicyError("unknown seat".into()))?.clone();
    let gecos = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)
        .ok()
        .flatten()
        .map(|(_, _, g, _)| g);
    let actions = plan_seat_delete(paths, &seat.id, &seat.account, seat.slot, seat.uid, gecos.as_deref())?;
    execute_cleanup_actions(paths, &ledger, &actions)?;
    ledger.seats.retain(|s| s.id != seat_id);
    save_ledger(paths, &ledger).map_err(|e| PolicyError(e.to_string()))
}

/// Runs live-aware crash recovery (preserves active seats!) or full uninstall (S3).
pub fn run_cleanup(paths: &SeatPaths, uninstall: bool) -> Result<(), PolicyError> {
    let ledger = load_ledger(paths).map_err(|e| PolicyError(e.to_string()))?;
    let actions = if uninstall {
        let mut gecos_list = Vec::new();
        for seat in &ledger.seats {
            if let Ok(Some((_, _, g, _))) = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account) {
                gecos_list.push((seat.account.clone(), g));
            }
        }
        plan_uninstall(paths, &ledger, &gecos_list)?
    } else {
        let active = list_active_seat_units(&ledger);
        plan_crash_recovery(paths, &ledger, &active)
    };
    execute_cleanup_actions(paths, &ledger, &actions)
}

/// Executes cleanup actions strictly in planned order (S3).
pub fn execute_cleanup_actions(paths: &SeatPaths, ledger: &Ledger, actions: &[CleanupAction]) -> Result<(), PolicyError> {
    let _ = paths;
    for action in actions {
        match action {
            CleanupAction::StopUnit(unit) => {
                let _ = Command::new("/usr/bin/systemctl").args(["stop", unit]).status();
            }
            CleanupAction::StopSlice(uid) => {
                let _ = Command::new("/usr/bin/systemctl").args(["stop", &format!("user-{uid}.slice")]).status();
            }
            CleanupAction::TeardownNetns { slot } => {
                let remaining: Vec<SeatNet> = active_seat_nets(ledger, None)
                    .into_iter()
                    .filter(|n| n.slot != *slot)
                    .collect();
                let _ = teardown_seat_netns(*slot, &remaining);
            }
            CleanupAction::UnmountTree(dir) => {
                let _ = unmount_stage_tree(dir);
            }
            CleanupAction::RemoveFileIfExists(p) => {
                remove_file_no_follow(p).map_err(|e| PolicyError(format!("rm {}: {e}", p.display())))?;
            }
            CleanupAction::RemoveDirTreeIfExists(p) => {
                if p.exists() && !p.is_symlink() {
                    fs::remove_dir_all(p).map_err(|e| PolicyError(format!("rmdir {}: {e}", p.display())))?;
                }
            }
            CleanupAction::DeleteManagedUser { account, seat_id } => {
                if let Ok(Some((_, _, gecos, _))) = lookup_passwd_entry(Path::new("/etc/passwd"), account) {
                    verify_managed_account_record(account, &gecos, seat_id)?;
                    run_checked(Command::new("/usr/bin/userdel").arg(account), "userdel")?;
                }
            }
            CleanupAction::DaemonReload => {
                let _ = Command::new("/usr/bin/systemctl").arg("daemon-reload").status();
            }
            CleanupAction::ReloadAndTriggerUdev => {
                if let Some(udevadm) = find_tool("udevadm") {
                    let _ = Command::new(&udevadm).args(["control", "--reload"]).status();
                    let _ = Command::new(&udevadm)
                        .args(["trigger", "--subsystem-match=input", "--subsystem-match=hidraw"])
                        .status();
                }
            }
        }
    }
    Ok(())
}

/// Evaluates udev `node-owner` reading `phys` directly from `<sysfs><devpath>` (S3).
pub fn run_node_owner(paths: &SeatPaths, sysfs_root: &Path, devpath: &str, is_kbd_or_mouse: bool) -> String {
    let Some(phys) = read_phys_from_sysfs(sysfs_root, devpath) else {
        return String::new();
    };
    let vouched = vouch_filename(&phys).ok().and_then(|name| {
        let p = paths.vouched_dir().join(name);
        let meta = fs::symlink_metadata(&p).ok()?;
        if meta.file_type().is_symlink() || meta.uid() != 0 {
            return None;
        }
        fs::read_to_string(&p).ok().map(|s| s.trim().to_owned())
    });
    match decide_node_owner(&phys, vouched.as_deref(), is_kbd_or_mouse) {
        NodeOwnerDecision::AssignSeat { account, logind_seat } => {
            format!("RL_SEAT_USER={account}\nRL_SEAT={logind_seat}\n")
        }
        NodeOwnerDecision::RefuseRootOnly => "RL_SEAT_REFUSED=1\n".to_owned(),
        NodeOwnerDecision::LeaveHostUnchanged => String::new(),
    }
}

/// Safely copies an allowlisted trust file with `O_NOFOLLOW`, `nlink == 1`, `<= 8 MiB`,
/// and sets owner `0:seat_gid` mode `0640` so the seat can read (never write) it (S6).
pub fn copy_trust_file(
    src_dir: &Path,
    dst_dir: &Path,
    file_name: &str,
    owner_uid: u32,
    seat_gid: u32,
) -> Result<(), PolicyError> {
    if !is_trust_copy_file_allowed(file_name) {
        return Err(PolicyError(format!("file {file_name} forbidden in trust copy")));
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(src_dir.join(file_name))
        .map_err(|e| PolicyError(format!("open trust src {file_name}: {e}")))?;
    let meta = f.metadata().map_err(|e| PolicyError(e.to_string()))?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner_uid || meta.len() > MAX_TRUST_FILE_BYTES {
        return Err(PolicyError(format!("trust src {file_name} failed regular/nlink/owner/size check")));
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    f.read_to_end(&mut data).map_err(|e| PolicyError(e.to_string()))?;
    let dst = dst_dir.join(file_name);
    write_private_file(&dst, &data, 0o640).map_err(|e| PolicyError(e.to_string()))?;
    chown_path(&dst, 0, seat_gid, 0o640)
}

/// Runs `doctor` checks: netns/nftables (S1), idmapped mounts (S4), `/dev/cuse` (D5), cgroup v2, owner.
pub fn run_doctor(paths: &SeatPaths) -> Vec<DoctorCheck> {
    let net_res = check_net_prereqs();
    let cuse_res = fs::symlink_metadata("/dev/cuse")
        .map_err(|e| e.to_string())
        .and_then(|m| validate_cuse_node(m.file_type().is_char_device(), m.uid(), m.gid(), m.mode()).map_err(|e| e.0));
    let idmap_probe_dir = load_ledger(paths)
        .ok()
        .and_then(|l| probe_owner_steam_libraries(l.owner_uid).into_iter().next().map(|p| p.path.join("steamapps/common")))
        .unwrap_or_else(|| paths.state_dir.clone());
    let idmap_res = if idmap_probe_dir.is_dir() {
        linux_idmap::probe_idmap_support(&idmap_probe_dir)
    } else {
        Err(format!("probe directory {} missing", idmap_probe_dir.display()))
    };
    let cg2 = Path::new("/sys/fs/cgroup/cgroup.controllers").is_file();
    let owner_ok = paths.state_dir.join("owner").is_file();
    vec![
        DoctorCheck { id: "netns_nftables", ok: net_res.is_ok(), detail: net_res.err().unwrap_or_else(|| "ip netns and nftables ready".into()) },
        DoctorCheck { id: "idmapped_mounts", ok: idmap_res.is_ok(), detail: idmap_res.err().unwrap_or_else(|| format!("idmapped RO mounts supported on {}", idmap_probe_dir.display())) },
        DoctorCheck { id: "cuse_node", ok: cuse_res.is_ok(), detail: cuse_res.err().unwrap_or_else(|| "/dev/cuse is char root:root 0600".into()) },
        DoctorCheck { id: "cgroup_v2", ok: cg2, detail: if cg2 { "unified cgroup v2 active" } else { "cgroup v2 missing" }.into() },
        DoctorCheck { id: "owner_recorded", ok: owner_ok, detail: if owner_ok { "owner uid recorded" } else { "run rubylight-seats enable --owner <user>" }.into() },
    ]
}

fn copy_steam_manifests(src_steamapps: &Path, dst_manifests: &Path, owner_uid: u32) -> Result<(), PolicyError> {
    let entries = fs::read_dir(src_steamapps).map_err(|e| PolicyError(e.to_string()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        if !is_safe_manifest_name(name_str) {
            continue;
        }
        let Ok(mut f) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(entry.path()) else {
            continue;
        };
        let Ok(meta) = f.metadata() else { continue };
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner_uid || meta.len() > MAX_MANIFEST_BYTES {
            continue;
        }
        let mut buf = Vec::with_capacity(meta.len() as usize);
        if f.read_to_end(&mut buf).is_ok() {
            let _ = write_private_file(&dst_manifests.join(name_str), &buf, 0o444);
        }
    }
    Ok(())
}

fn unmount_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    Command::new("/usr/bin/umount").arg(&*s).status().is_ok_and(|st| st.success())
        || Command::new("/usr/bin/umount").args(["-l", &*s]).status().is_ok_and(|st| st.success())
}

/// Unmounts all staged `common` mounts under `seat_stage_dir` and removes directories ONLY after unmount succeeds (S3).
fn unmount_stage_tree(seat_stage_dir: &Path) -> Result<(), PolicyError> {
    if !seat_stage_dir.is_dir() {
        return Ok(());
    }
    let mut all_unmounted = true;
    if let Ok(entries) = fs::read_dir(seat_stage_dir) {
        for entry in entries.flatten() {
            let common = entry.path().join("common");
            if common.exists() && is_mountpoint(&common) && !unmount_path(&common) {
                all_unmounted = false;
            }
            if all_unmounted {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    if all_unmounted {
        let _ = fs::remove_dir(seat_stage_dir);
    }
    Ok(())
}

fn is_mountpoint(path: &Path) -> bool {
    let target = path.to_string_lossy();
    fs::read_to_string("/proc/self/mountinfo")
        .map(|m| m.lines().any(|l| l.split_whitespace().nth(4) == Some(&*target)))
        .unwrap_or(false)
}

fn probe_owner_steam_libraries(owner_uid: u32) -> Vec<DirProbe> {
    let Some((_, home)) = lookup_owner_ids(owner_uid) else { return Vec::new() };
    let Ok(text) = fs::read_to_string(home.join(".local/share/Steam/config/libraryfolders.vdf")) else { return Vec::new() };
    let Ok(paths) = parse_libraryfolders_vdf(&text) else { return Vec::new() };
    paths
        .into_iter()
        .filter_map(|p| {
            let root_meta = fs::symlink_metadata(&p).ok()?;
            let common = p.join("steamapps/common");
            let c_meta = fs::symlink_metadata(&common).ok();
            let fs_type = detect_fs_type(&p).unwrap_or_else(|| "unknown".into());
            Some(DirProbe {
                path: p,
                is_dir: root_meta.is_dir(),
                is_symlink: root_meta.file_type().is_symlink(),
                owner_uid: root_meta.uid(),
                fs_type,
                has_common: c_meta.as_ref().is_some_and(|m| m.is_dir()),
                common_is_symlink: c_meta.as_ref().is_some_and(|m| m.file_type().is_symlink()),
                common_owner_uid: c_meta.as_ref().map_or(u32::MAX, |m| m.uid()),
            })
        })
        .collect()
}

fn detect_fs_type(path: &Path) -> Option<String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let target = path.to_string_lossy();
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.lines() {
        let (pre, post) = line.split_once(" - ")?;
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
fn chown_path(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<(), PolicyError> {
    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| PolicyError("nul in path".into()))?;
    // SAFETY: `cpath` is NUL-terminated; `lchown` never follows symlinks.
    if unsafe { libc::lchown(cpath.as_ptr(), uid, gid) } != 0 {
        return Err(PolicyError(format!("lchown {} failed: {}", path.display(), io::Error::last_os_error())));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| PolicyError(e.to_string()))
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<(), PolicyError> {
    let out = cmd.output().map_err(|e| PolicyError(format!("{label}: {e}")))?;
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
    fn trust_copy_rejects_symlinks_hardlinks_secrets_and_sets_seat_gid_s6() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        let meta = fs::metadata(&src).unwrap();
        let (uid, gid) = (meta.uid(), meta.gid());

        fs::write(src.join("key.pem"), b"secret").unwrap();
        assert!(copy_trust_file(&src, &dst, "key.pem", uid, gid).is_err());

        fs::write(src.join("real.json"), b"{}").unwrap();
        symlink(src.join("real.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid).is_err());

        fs::remove_file(src.join("assigned-clients.json")).unwrap();
        fs::write(src.join("seat-defaults.json"), b"{}").unwrap();
        fs::hard_link(src.join("seat-defaults.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid).is_err());

        // Non-root test: lchown(0, gid) requires root; verify chgrp failure when non-root proves
        // `copy_trust_file` actually calls `lchown(0, seat_gid)` (S6) and succeeds as root!
        fs::remove_file(src.join("seat-defaults.json")).unwrap();
        let res = copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid);
        if uid == 0 {
            assert!(res.is_ok());
            let dm = fs::metadata(dst.join("assigned-clients.json")).unwrap();
            assert_eq!((dm.uid(), dm.gid(), dm.mode() & 0o777), (0, gid, 0o640));
        } else {
            assert!(res.unwrap_err().0.contains("lchown"));
        }
    }

    #[test]
    fn node_owner_uses_sysfs_devpath_and_fails_closed_without_root_vouch_s3() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = SeatPaths {
            state_dir: tmp.path().join("var"),
            run_dir: tmp.path().join("run"),
            stage_dir: tmp.path().join("stage"),
            systemd_run_dir: tmp.path().join("systemd"),
        };
        let sys = tmp.path().join("sys");
        let dev = sys.join("devices/virtual/input/input5/event9/device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("phys"), "rubylight-seat:001122334455:abcd\n").unwrap();
        fs::create_dir_all(paths.vouched_dir()).unwrap();

        // Reads phys from sysfs DEVPATH (no ENV{PHYS} needed) and fails closed without root vouch.
        assert_eq!(
            run_node_owner(&paths, &sys, "/devices/virtual/input/input5/event9", false),
            "RL_SEAT_REFUSED=1\n"
        );
    }
}
