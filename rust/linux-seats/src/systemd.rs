//! Thin OS and systemd adapter for `rubylight-seats`.

use crate::model::{
    Ledger, MAX_SLOT, MAX_TRUST_FILE_BYTES, MIN_SLOT, PolicyError, SEAT_GROUPS, SeatPaths,
    SeatRecord, SeatSlot, SeatState, decide_node_owner, expected_gecos, is_trust_copy_file_allowed,
    parse_managed_account, read_phys_from_sysfs, render_seat_env, render_seat_service_dropin,
    render_user_slice_dropin, validate_owner_uid, validate_seat_id, verify_managed_account_record,
    vouch_filename,
};
use crate::mounts::{
    MAX_MANIFEST_BYTES, is_safe_manifest_name, linux_idmap, mountinfo_line_is_ro_hardened,
    probe_owner_libraries,
};
use crate::network::{
    PASTA_ACCOUNT, PASTA_GECOS, PrepareLock, SeatNet, check_net_prereqs, cleanup_single_seat_pasta,
    delete_nft_table, find_tool, firewall_port_advice, setup_seat_netns, teardown_seat_netns,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub struct PasswdRow {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: PathBuf,
}

pub fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn passwd_rows(path: &Path) -> io::Result<Vec<PasswdRow>> {
    Ok(fs::read_to_string(path)?
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split(':').collect();
            (p.len() >= 6)
                .then(|| {
                    Some(PasswdRow {
                        name: p[0].into(),
                        uid: p[2].parse().ok()?,
                        gid: p[3].parse().ok()?,
                        gecos: p[4].into(),
                        home: PathBuf::from(p[5]),
                    })
                })
                .flatten()
        })
        .collect())
}

pub fn lookup_passwd_entry(path: &Path, account: &str) -> io::Result<Option<PasswdRow>> {
    Ok(passwd_rows(path)?.into_iter().find(|r| r.name == account))
}

pub fn discover_managed_accounts_from_passwd(path: &Path) -> Vec<(String, u32, String)> {
    passwd_rows(path)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            let id = r.gecos.strip_prefix("rubylight-seat=")?;
            (r.uid > 0 && verify_managed_account_record(&r.name, &r.gecos, id).is_ok())
                .then(|| (r.name, r.uid, id.to_owned()))
        })
        .collect()
}

pub fn lookup_owner_ids(uid: u32) -> Option<(u32, PathBuf)> {
    passwd_rows(Path::new("/etc/passwd"))
        .ok()?
        .into_iter()
        .find(|r| r.uid == uid)
        .map(|r| (r.gid, r.home))
}

pub fn load_ledger(paths: &SeatPaths) -> io::Result<Ledger> {
    serde_json::from_slice(&fs::read(paths.state_dir.join("ledger.json"))?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn save_ledger(paths: &SeatPaths, ledger: &Ledger) -> io::Result<()> {
    fs::create_dir_all(&paths.state_dir)?;
    chmod(&paths.state_dir, 0o711)?;
    let tmp = paths.state_dir.join("ledger.json.tmp");
    write_private_file(
        &tmp,
        &serde_json::to_vec_pretty(ledger).map_err(io::Error::other)?,
        0o600,
    )?;
    fs::rename(&tmp, paths.state_dir.join("ledger.json"))?;
    let _ = write_seats_live_file(paths, ledger);
    Ok(())
}

pub fn write_private_file(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut f = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(mode)
        .open(path)?;
    f.write_all(bytes)?;
    chmod(path, mode)?;
    f.sync_all()
}

pub fn remove_file_no_follow(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            fs::remove_file(path)?;
            if let Some(p) = path.parent().filter(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.ends_with(".d"))
            }) {
                let _ = fs::remove_dir(p);
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn random_hex_32() -> io::Result<String> {
    let mut buf = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn systemctl(args: &[&str]) -> bool {
    Command::new("/usr/bin/systemctl")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// Reloads udev rules without triggering host input/hidraw devices (triggering would disrupt an
/// active seat0 player; host `/dev/hidraw*` is already blocked by `DevicePolicy=closed` omitting
/// `char-hidraw` in `rubylight-seat@.service`).
fn reload_udev_rules() {
    if let Some(u) = find_tool("udevadm") {
        let _ = Command::new(&u).args(["control", "--reload"]).status();
    }
}

/// Never targets `user-0.slice` (F7).
pub fn slice_unit_for_uid(uid: Option<u32>) -> Option<String> {
    uid.filter(|&u| u > 0).map(|u| format!("user-{u}.slice"))
}

fn stop_seat_runtime(paths: &SeatPaths, account: &str, uid: Option<u32>) {
    systemctl(&["stop", &format!("rubylight-seat@{account}.service")]);
    systemctl(&["stop", &format!("rubylight-seat-prepare@{account}.service")]);
    if let Some(slice) = slice_unit_for_uid(uid) {
        systemctl(&["stop", &slice]);
    }
    let _ = remove_file_no_follow(&paths.seat_env_file(account));
    let _ = remove_file_no_follow(&paths.service_dropin(account));
    if let Some(u) = uid.filter(|&u| u > 0) {
        let _ = remove_file_no_follow(&paths.slice_dropin(u));
    }
    systemctl(&["daemon-reload"]);
}

fn write_seats_live_file(paths: &SeatPaths, ledger: &Ledger) -> io::Result<()> {
    #[derive(serde::Serialize)]
    struct Live<'a> {
        name: &'a str,
        base_port: u16,
    }
    let live: Vec<_> = ledger
        .seats
        .iter()
        .filter(|s| s.state == SeatState::Running)
        .map(|s| Live {
            name: &s.name,
            base_port: s.slot.base_port(),
        })
        .collect();
    let dst = paths.seats_live_file();
    if live.is_empty() {
        return remove_file_no_follow(&dst);
    }
    if let Some(p) = dst.parent() {
        fs::create_dir_all(p)?;
        chmod(p, 0o755)?;
    }
    let tmp = paths.run_dir.join(".seats-live.json.tmp");
    write_private_file(
        &tmp,
        &serde_json::to_vec(&live).map_err(io::Error::other)?,
        0o644,
    )?;
    fs::rename(&tmp, &dst)
}

pub fn enable_owner(paths: &SeatPaths, owner_name: &str) -> Result<Ledger, PolicyError> {
    let row = lookup_passwd_entry(Path::new("/etc/passwd"), owner_name)?
        .ok_or_else(|| PolicyError(format!("owner account {owner_name} not found")))?;
    validate_owner_uid(row.uid)?;
    write_private_file(
        &paths.state_dir.join("owner"),
        format!("{}\n", row.uid).as_bytes(),
        0o600,
    )?;
    let ledger = match load_ledger(paths) {
        Ok(mut l) => {
            l.owner_uid = row.uid;
            l
        }
        Err(_) => Ledger::new(row.uid)?,
    };
    save_ledger(paths, &ledger)?;
    Ok(ledger)
}

pub fn create_seat(paths: &SeatPaths, display_name: &str) -> Result<SeatRecord, PolicyError> {
    let mut ledger = load_ledger(paths)?;
    let rec = ledger
        .add_seat(random_hex_32()?[..12].into(), display_name.into())?
        .clone();
    let (home, cfg, trust) = (
        paths.seat_data(&rec.id).join("home"),
        paths.seat_data(&rec.id).join("config"),
        paths.seat_trust(&rec.id),
    );
    let res = (|| -> Result<u32, PolicyError> {
        for d in [&home, &cfg, &trust] {
            fs::create_dir_all(d)?;
        }
        ensure_managed_os_account(&rec.account, &expected_gecos(&rec.id), &home)?;
        let row = lookup_passwd_entry(Path::new("/etc/passwd"), &rec.account)?
            .ok_or_else(|| PolicyError("created account missing".into()))?;
        verify_managed_account_record(&rec.account, &row.gecos, &rec.id)?;
        chown_path(&home, row.uid, row.gid, 0o700)?;
        chown_path(&cfg, row.uid, row.gid, 0o700)?;
        chown_path(&trust, 0, row.gid, 0o750)?;
        Ok(row.uid)
    })();
    let uid = match res {
        Ok(u) => u,
        Err(e) => {
            let _ = delete_verified_os_account(&rec.account, &rec.id);
            let _ = fs::remove_dir_all(paths.seat_data(&rec.id));
            let _ = fs::remove_dir_all(&trust);
            return Err(e);
        }
    };
    let entry = ledger
        .seats
        .iter_mut()
        .find(|s| s.id == rec.id)
        .expect("present");
    entry.uid = Some(uid);
    let out = entry.clone();
    save_ledger(paths, &ledger)?;
    Ok(out)
}

fn ensure_managed_os_account(account: &str, gecos: &str, home: &Path) -> Result<(), PolicyError> {
    parse_managed_account(account)?;
    if let Some(row) = lookup_passwd_entry(Path::new("/etc/passwd"), account)? {
        if row.gecos != gecos {
            return Err(PolicyError(format!(
                "refusing to reuse {account}: GECOS mismatch"
            )));
        }
        return Ok(());
    }
    let useradd = find_tool("useradd").ok_or_else(|| PolicyError("useradd missing".into()))?;
    let mut cmd = Command::new(useradd);
    cmd.args([
        "--system",
        "--no-create-home",
        "--home-dir",
        home.to_str()
            .ok_or_else(|| PolicyError("bad home".into()))?,
        "--shell",
        "/usr/sbin/nologin",
        "--comment",
        gecos,
    ]);
    if fs::read_to_string("/etc/group").is_ok_and(|g| g.lines().any(|l| l.starts_with("render:"))) {
        cmd.args(["--groups", &SEAT_GROUPS.join(",")]);
    }
    run_checked(cmd.arg(account), "useradd")
}

fn delete_verified_os_account(account: &str, seat_id: &str) -> Result<(), PolicyError> {
    if let Some(row) = lookup_passwd_entry(Path::new("/etc/passwd"), account)? {
        verify_managed_account_record(account, &row.gecos, seat_id)?;
        let userdel = find_tool("userdel").ok_or_else(|| PolicyError("userdel missing".into()))?;
        run_checked(Command::new(userdel).arg(account), "userdel")?;
    }
    Ok(())
}

pub fn run_serve(paths: &SeatPaths) -> Result<(), PolicyError> {
    fs::create_dir_all(&paths.run_dir)?;
    let listener = crate::pads::bind_pads_sock(paths)?;
    // Do NOT run `udevadm trigger` here: `rubylight-seats.service` sets `ProtectKernelTunables=yes`
    // (read-only `/sys` -> silent EROFS) and triggering host input/hidraw devices would disrupt
    // someone actively playing on seat0. Host `/dev/hidraw*` is blocked from every seat by cgroup
    // `DevicePolicy=closed` in `rubylight-seat@.service` (which omits `char-hidraw` entirely), while
    // seat virtual pads are matched on creation by `95-rubylight-seats.rules`.
    if let Ok(sock_path) = std::env::var("NOTIFY_SOCKET")
        && let Ok(sock) = UnixDatagram::unbound()
    {
        let _ = sock.send_to(b"READY=1\n", &sock_path);
    }
    crate::pads::accept_pads_loop(paths, listener);
    Ok(())
}

/// Enumerates literal `/dev/dri/renderD<N>` nodes in `dir` (sorted), never `/dev/dri/card*`.
pub fn enumerate_dri_render_devices_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            n.strip_prefix("renderD")
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|n| PathBuf::from("/dev/dri").join(n))
        .collect();
    out.sort();
    out
}

fn enumerate_nvidia_devices() -> Vec<PathBuf> {
    let mut out: Vec<_> = fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            n == "nvidiactl"
                || n == "nvidia-uvm"
                || n.strip_prefix("nvidia")
                    .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|n| PathBuf::from("/dev").join(n))
        .collect();
    out.sort();
    out
}

fn enumerate_gpu_devices() -> Vec<PathBuf> {
    let mut out = enumerate_dri_render_devices_in(Path::new("/dev/dri"));
    out.extend(enumerate_nvidia_devices());
    out
}

pub fn start_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    validate_seat_id(seat_id)?;
    let lock = PrepareLock::acquire()?;
    let mut ledger = load_ledger(paths)?;
    for s in &mut ledger.seats {
        s.state = if systemctl(&[
            "is-active",
            "--quiet",
            &format!("rubylight-seat@{}.service", s.account),
        ]) {
            SeatState::Running
        } else {
            SeatState::Stopped
        };
    }
    let seat = ledger.can_start(seat_id)?.clone();
    let uid = seat
        .uid
        .filter(|&u| u > 0)
        .ok_or_else(|| PolicyError("seat has no valid uid".into()))?;
    let row = lookup_passwd_entry(Path::new("/etc/passwd"), &seat.account)?
        .ok_or_else(|| PolicyError("seat account missing".into()))?;
    if row.uid != uid {
        return Err(PolicyError("seat uid drifted".into()));
    }
    verify_managed_account_record(&seat.account, &row.gecos, &seat.id)?;

    let stage_res = (|| -> Result<(), PolicyError> {
        let env_file = paths.seat_env_file(&seat.account);
        write_private_file(
            &paths.slice_dropin(uid),
            render_user_slice_dropin(uid)?.as_bytes(),
            0o644,
        )?;
        let env = render_seat_env(
            &seat.id,
            &seat.name,
            &seat.account,
            seat.slot.base_port(),
            &paths.seat_data(&seat.id).join("config"),
            &paths.seat_trust(&seat.id),
        )?;
        write_private_file(&env_file, env.as_bytes(), 0o600)?;
        let libs = lookup_owner_ids(ledger.owner_uid)
            .map(|(_, h)| {
                probe_owner_libraries(
                    &h,
                    ledger.owner_uid,
                    &seat.id,
                    &paths.state_dir,
                    &paths.stage_dir,
                )
            })
            .unwrap_or_default();
        for (p, _) in libs.iter().flat_map(|l| &l.private_dirs) {
            fs::create_dir_all(p)?;
            chown_path(p, uid, row.gid, 0o700)?;
        }
        let unit = render_seat_service_dropin(
            &seat.account,
            uid,
            seat.slot,
            &paths.seat_data(&seat.id).join("home"),
            &libs,
            &env_file,
            &enumerate_gpu_devices(),
        )?;
        write_private_file(&paths.service_dropin(&seat.account), unit.as_bytes(), 0o644)?;
        run_checked(
            Command::new("/usr/bin/systemctl").arg("daemon-reload"),
            "daemon-reload",
        )?;
        run_checked(
            Command::new("/usr/bin/systemctl").args(["start", &format!("user-{uid}.slice")]),
            "start slice",
        )
    })();
    drop(lock);
    if let Err(err) = stage_res.and_then(|()| {
        run_checked(
            Command::new("/usr/bin/systemctl")
                .args(["start", &format!("rubylight-seat@{}.service", seat.account)]),
            "start seat",
        )
    }) {
        stop_seat_runtime(paths, &seat.account, Some(uid));
        return Err(err);
    }
    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Running;
    }
    save_ledger(paths, &ledger)?;
    Ok(())
}

pub fn run_prepare(paths: &SeatPaths, account: &str) -> Result<(), PolicyError> {
    let slot = parse_managed_account(account)?;
    let _lock = PrepareLock::acquire()?;
    let ledger = load_ledger(paths)?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.account == account && s.slot == slot)
        .ok_or_else(|| PolicyError(format!("unknown seat account {account}")))?;
    let row = lookup_passwd_entry(Path::new("/etc/passwd"), account)?
        .ok_or_else(|| PolicyError("seat account missing".into()))?;
    verify_managed_account_record(account, &row.gecos, &seat.id)?;
    let (owner_gid, owner_home) =
        lookup_owner_ids(ledger.owner_uid).ok_or_else(|| PolicyError("owner missing".into()))?;

    let _ = unmount_stage_tree(&paths.stage_dir.join(&seat.id));
    setup_seat_netns(SeatNet::for_slot(slot))?;
    let res = (|| -> Result<(), PolicyError> {
        let libs = probe_owner_libraries(
            &owner_home,
            ledger.owner_uid,
            &seat.id,
            &paths.state_dir,
            &paths.stage_dir,
        );
        if let Some(p) = paths.stage_dir.parent() {
            fs::create_dir_all(p)?;
            chmod(p, 0o711)?;
        }
        fs::create_dir_all(&paths.stage_dir)?;
        chmod(&paths.stage_dir, 0o700)?;
        for lib in &libs {
            fs::create_dir_all(&lib.stage_common)?;
            for sub in ["common", "compatdata", "shadercache", "downloading", "temp"] {
                fs::create_dir_all(lib.stage_manifests.join(sub))?;
            }
            copy_steam_manifests(
                &lib.source_steamapps,
                &lib.stage_manifests,
                ledger.owner_uid,
            )?;
            linux_idmap::mount_ro_idmapped(
                &lib.source_common,
                &lib.stage_common,
                ledger.owner_uid,
                owner_gid,
                row.uid,
                row.gid,
            )
            .map_err(|e| PolicyError(format!("idmapped RO mount failed (fail-closed): {e}")))?;
            let dst = lib.stage_common.to_string_lossy();
            if !fs::read_to_string("/proc/self/mountinfo")?
                .lines()
                .any(|l| mountinfo_line_is_ro_hardened(l, &dst))
            {
                let _ = unmount_path(&lib.stage_common);
                return Err(PolicyError("mountinfo verification failed".into()));
            }
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = unmount_stage_tree(&paths.stage_dir.join(&seat.id));
        let _ = teardown_seat_netns(slot);
    }
    res
}

pub fn run_seat_reap(account: &str) -> Result<(), PolicyError> {
    parse_managed_account(account)?;
    systemctl(&[
        "stop",
        "--no-block",
        &format!("rubylight-seat-prepare@{account}.service"),
    ]);
    Ok(())
}

pub fn run_teardown(paths: &SeatPaths, account: &str) -> Result<(), PolicyError> {
    let slot = parse_managed_account(account)?;
    let _lock = PrepareLock::acquire()?;
    let mut ledger = load_ledger(paths).ok();
    let seat = ledger
        .as_ref()
        .and_then(|l| l.seats.iter().find(|s| s.account == account).cloned());
    if let Some(slice) = slice_unit_for_uid(seat.as_ref().and_then(|s| s.uid)) {
        systemctl(&["stop", &slice]);
    }
    let net_res = teardown_seat_netns(slot);
    if let Some(ref s) = seat {
        let _ = unmount_stage_tree(&paths.stage_dir.join(&s.id));
        let _ = remove_file_no_follow(&paths.seat_env_file(&s.account));
        let _ = remove_file_no_follow(&paths.service_dropin(&s.account));
        if let Some(u) = s.uid.filter(|&u| u > 0) {
            let _ = remove_file_no_follow(&paths.slice_dropin(u));
        }
        systemctl(&["daemon-reload"]);
    }
    if let Some(ref mut l) = ledger {
        if let Some(s) = l.seats.iter_mut().find(|s| s.account == account) {
            s.state = SeatState::Stopped;
        }
        let _ = save_ledger(paths, l);
    }
    net_res
}

pub fn stop_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    let mut ledger = load_ledger(paths)?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.id == seat_id)
        .ok_or_else(|| PolicyError("unknown seat".into()))?
        .clone();
    stop_seat_runtime(paths, &seat.account, seat.uid);
    if let Some(s) = ledger.seats.iter_mut().find(|s| s.id == seat_id) {
        s.state = SeatState::Stopped;
    }
    save_ledger(paths, &ledger)?;
    Ok(())
}

pub fn delete_seat(paths: &SeatPaths, seat_id: &str) -> Result<(), PolicyError> {
    let mut ledger = load_ledger(paths)?;
    let seat = ledger
        .seats
        .iter()
        .find(|s| s.id == seat_id)
        .ok_or_else(|| PolicyError("unknown seat".into()))?
        .clone();
    stop_seat_runtime(paths, &seat.account, seat.uid);
    delete_verified_os_account(&seat.account, &seat.id)?;
    for d in [paths.seat_data(&seat.id), paths.seat_trust(&seat.id)] {
        if d.exists() && !d.is_symlink() {
            fs::remove_dir_all(&d)?;
        }
    }
    systemctl(&["daemon-reload"]);
    reload_udev_rules();
    ledger.seats.retain(|s| s.id != seat_id);
    save_ledger(paths, &ledger)?;
    Ok(())
}

pub fn run_cleanup(paths: &SeatPaths, uninstall: bool) -> Result<(), PolicyError> {
    if !uninstall {
        let Ok(mut ledger) = load_ledger(paths) else {
            return Ok(());
        };
        let mut active = 0usize;
        for s in &mut ledger.seats {
            if systemctl(&[
                "is-active",
                "--quiet",
                &format!("rubylight-seat@{}.service", s.account),
            ]) {
                s.state = SeatState::Running;
                active += 1;
            } else {
                s.state = SeatState::Stopped;
                stop_seat_runtime(paths, &s.account, s.uid);
            }
        }
        let _ = save_ledger(paths, &ledger);
        if active == 0 {
            for f in [paths.pads_sock(), paths.seats_live_file()] {
                let _ = remove_file_no_follow(&f);
            }
            let _ = fs::remove_dir_all(paths.vouched_dir());
            reload_udev_rules();
        }
        return Ok(());
    }
    // F7: Full uninstall works even when ledger.json is missing/corrupt.
    systemctl(&["stop", "rubylight-seats.service"]);
    let mut targets: Vec<(String, Option<u32>, String)> = load_ledger(paths)
        .map(|l| {
            l.seats
                .into_iter()
                .map(|s| (s.account, s.uid, s.id))
                .collect()
        })
        .unwrap_or_default();
    for (a, u, id) in discover_managed_accounts_from_passwd(Path::new("/etc/passwd")) {
        if !targets.iter().any(|(x, _, _)| x == &a) {
            targets.push((a, Some(u), id));
        }
    }
    for (a, u, id) in targets {
        stop_seat_runtime(paths, &a, u);
        if let Ok(slot) = parse_managed_account(&a) {
            cleanup_single_seat_pasta(SeatNet::for_slot(slot));
        }
        let _ = unmount_stage_tree(&paths.stage_dir.join(&id));
        delete_verified_os_account(&a, &id)?;
        for d in [paths.seat_data(&id), paths.seat_trust(&id)] {
            if d.exists() && !d.is_symlink() {
                let _ = fs::remove_dir_all(&d);
            }
        }
    }
    for n in MIN_SLOT..=MAX_SLOT {
        cleanup_single_seat_pasta(SeatNet::for_slot(SeatSlot::new(n).expect("valid")));
    }
    delete_nft_table();
    if let Ok(Some(row)) = lookup_passwd_entry(Path::new("/etc/passwd"), PASTA_ACCOUNT)
        && row.gecos == PASTA_GECOS
        && let Some(userdel) = find_tool("userdel")
    {
        let _ = Command::new(userdel).arg(PASTA_ACCOUNT).status();
    }
    for f in [
        paths.pads_sock(),
        paths.run_dir.join("seats.sock"),
        paths.seats_live_file(),
        paths.state_dir.join("ledger.json"),
        paths.state_dir.join("owner"),
    ] {
        let _ = remove_file_no_follow(&f);
    }
    for d in [
        paths.vouched_dir(),
        paths.run_dir.join("seats"),
        paths.run_dir.join("pads"),
    ] {
        if d.exists() && !d.is_symlink() {
            let _ = fs::remove_dir_all(&d);
        }
    }
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    cleanup_stage_dir_and_parent(&paths.stage_dir, &mountinfo, unmount_path);
    for d in [
        paths.state_dir.join("seats"),
        paths.state_dir.join("trust"),
        paths.state_dir.clone(),
    ] {
        let _ = fs::remove_dir(&d);
    }
    systemctl(&["daemon-reload"]);
    reload_udev_rules();
    Ok(())
}

pub fn vouch_pad(paths: &SeatPaths, account: &str, phys: &str) -> Result<PathBuf, PolicyError> {
    parse_managed_account(account)?;
    let dir = paths.vouched_dir();
    fs::create_dir_all(&dir)?;
    chmod(&dir, 0o700)?;
    let p = dir.join(vouch_filename(phys)?);
    write_private_file(&p, format!("{account}\n").as_bytes(), 0o600)?;
    Ok(p)
}

pub fn run_node_owner(
    paths: &SeatPaths,
    sysfs_root: &Path,
    devpath: &str,
    is_kbd_or_mouse: bool,
) -> String {
    let Some(phys) = read_phys_from_sysfs(sysfs_root, devpath) else {
        return String::new();
    };
    let vouched = vouch_filename(&phys).ok().and_then(|name| {
        let p = paths.vouched_dir().join(name);
        let m = fs::symlink_metadata(&p).ok()?;
        (!m.file_type().is_symlink() && m.uid() == 0)
            .then(|| fs::read_to_string(&p).ok().map(|s| s.trim().to_owned()))
            .flatten()
    });
    decide_node_owner(&phys, vouched.as_deref(), is_kbd_or_mouse)
}

pub fn copy_trust_file(
    src_dir: &Path,
    dst_dir: &Path,
    file_name: &str,
    owner_uid: u32,
    seat_gid: u32,
) -> Result<(), PolicyError> {
    if !is_trust_copy_file_allowed(file_name) {
        return Err(PolicyError(format!("file {file_name} forbidden")));
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(src_dir.join(file_name))?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != owner_uid || m.len() > MAX_TRUST_FILE_BYTES {
        return Err(PolicyError(format!(
            "trust src {file_name} failed safety check"
        )));
    }
    let mut data = Vec::with_capacity(m.len() as usize);
    f.read_to_end(&mut data)?;
    let tmp = dst_dir.join(format!(".{file_name}.tmp"));
    write_private_file(&tmp, &data, 0o640)?;
    chown_path(&tmp, 0, seat_gid, 0o640)?;
    fs::rename(&tmp, dst_dir.join(file_name))?;
    Ok(())
}

pub fn run_doctor(paths: &SeatPaths) -> Vec<DoctorCheck> {
    let chk = |id, r: Result<String, String>| DoctorCheck {
        id,
        ok: r.is_ok(),
        detail: r.unwrap_or_else(|e| e),
    };
    let uinput = fs::symlink_metadata("/dev/uinput")
        .map_err(|e| format!("/dev/uinput missing ({e})"))
        .and_then(|m| {
            m.file_type()
                .is_char_device()
                .then(|| "/dev/uinput ready".into())
                .ok_or_else(|| "/dev/uinput not char".into())
        });
    let ledger = load_ledger(paths).ok();
    let idmap_dir = ledger
        .as_ref()
        .and_then(|l| {
            lookup_owner_ids(l.owner_uid).and_then(|(_, h)| {
                probe_owner_libraries(
                    &h,
                    l.owner_uid,
                    "000000000000",
                    &paths.state_dir,
                    &paths.stage_dir,
                )
                .into_iter()
                .next()
                .map(|m| m.source_common)
            })
        })
        .unwrap_or_else(|| paths.state_dir.clone());
    let idmap = if idmap_dir.is_dir() {
        linux_idmap::probe_idmap_support(&idmap_dir)
            .map(|()| format!("idmap ready on {}", idmap_dir.display()))
    } else {
        Err(format!("{} missing", idmap_dir.display()))
    };
    let sd = Command::new("/usr/bin/systemctl")
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())
        .and_then(|o| {
            let v: u32 = String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or("bad systemd version")?;
            if v < 247 {
                Err(format!("systemd {v} < 247"))
            } else {
                Ok(format!("systemd {v}"))
            }
        });
    let slots: Vec<_> = ledger
        .as_ref()
        .map(|l| l.seats.iter().map(|s| s.slot).collect())
        .unwrap_or_default();
    let cg2 = Path::new("/sys/fs/cgroup/cgroup.controllers").is_file();
    let owner = paths.state_dir.join("owner").is_file();
    vec![
        chk("pasta_and_nftables", check_net_prereqs()),
        chk("systemd_version", sd),
        chk("idmapped_mounts", idmap),
        chk("uinput_node", uinput),
        DoctorCheck {
            id: "cgroup_v2",
            ok: cg2,
            detail: if cg2 { "active" } else { "missing" }.into(),
        },
        DoctorCheck {
            id: "inbound_firewall",
            ok: true,
            detail: firewall_port_advice(&slots),
        },
        DoctorCheck {
            id: "owner_recorded",
            ok: owner,
            detail: if owner {
                "recorded"
            } else {
                "run enable --owner"
            }
            .into(),
        },
    ]
}

fn copy_steam_manifests(src: &Path, dst: &Path, owner_uid: u32) -> Result<(), PolicyError> {
    for entry in fs::read_dir(src)?.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str().filter(|n| is_safe_manifest_name(n)) else {
            continue;
        };
        let Ok(mut f) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(entry.path())
        else {
            continue;
        };
        let Ok(m) = f.metadata() else {
            continue;
        };
        if !m.is_file() || m.nlink() != 1 || m.uid() != owner_uid || m.len() > MAX_MANIFEST_BYTES {
            continue;
        }
        let mut buf = Vec::with_capacity(m.len() as usize);
        if f.read_to_end(&mut buf).is_ok() {
            let _ = write_private_file(&dst.join(s), &buf, 0o444);
        }
    }
    Ok(())
}

fn unmount_path(path: &Path) -> bool {
    let Some(u) = find_tool("umount") else {
        return false;
    };
    let s = path.to_string_lossy();
    Command::new(&u)
        .arg(&*s)
        .status()
        .is_ok_and(|st| st.success())
        || Command::new(&u)
            .args(["-l", &*s])
            .status()
            .is_ok_and(|st| st.success())
}

fn unmount_stage_tree(dir: &Path) -> Result<(), PolicyError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mi = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut ok = true;
    for e in fs::read_dir(dir)?.flatten() {
        let com = e.path().join("common");
        let t = com.to_string_lossy();
        if com.exists()
            && mi.lines().any(|l| l.split_whitespace().nth(4) == Some(&*t))
            && !unmount_path(&com)
        {
            ok = false;
        }
        if ok {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    if ok {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// Unmounts every mountpoint at or beneath `stage_dir` (deepest-first) before removing
/// `stage_dir` and its parent directory. Never hardcodes `/run/rubylight-seats` and refuses
/// removal if any unmount fails or if the parent is a top-level system directory.
fn cleanup_stage_dir_and_parent(
    stage_dir: &Path,
    mountinfo: &str,
    mut unmount_fn: impl FnMut(&Path) -> bool,
) -> bool {
    let stage_str = stage_dir.to_string_lossy();
    let stage_prefix = stage_str.trim_end_matches('/');
    let mut mounts: Vec<String> = mountinfo
        .lines()
        .filter_map(|l| l.split_whitespace().nth(4))
        .filter(|mp| {
            *mp == stage_prefix
                || mp
                    .strip_prefix(stage_prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .map(str::to_owned)
        .collect();
    mounts.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| b.cmp(a)));
    mounts.dedup();
    let mut all_ok = true;
    for mp in &mounts {
        if !unmount_fn(Path::new(mp)) {
            all_ok = false;
        }
    }
    if !all_ok {
        return false;
    }
    if stage_dir.exists() && !stage_dir.is_symlink() {
        let _ = fs::remove_dir_all(stage_dir);
    }
    if let Some(parent) = stage_dir.parent()
        && !matches!(
            parent.to_str(),
            None | Some("") | Some("/") | Some("/run") | Some("/var") | Some("/tmp")
        )
        && parent.exists()
        && !parent.is_symlink()
    {
        let _ = fs::remove_dir_all(parent);
    }
    true
}

#[allow(unsafe_code)]
pub fn chown_path(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<(), PolicyError> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| PolicyError("nul".into()))?;
    if unsafe { libc::lchown(c.as_ptr(), uid, gid) } != 0 {
        return Err(PolicyError(format!(
            "lchown {}: {}",
            path.display(),
            io::Error::last_os_error()
        )));
    }
    chmod(path, mode)?;
    Ok(())
}

pub fn run_checked(cmd: &mut Command, label: &str) -> Result<(), PolicyError> {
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
    fn trust_copy_and_f7_slice_zero_and_ledgerless_uninstall() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        let m = fs::metadata(&src).unwrap();
        let (uid, gid) = (m.uid(), m.gid());
        fs::write(src.join("key.pem"), b"s").unwrap();
        assert!(copy_trust_file(&src, &dst, "key.pem", uid, gid).is_err());
        fs::write(src.join("real.json"), b"{}").unwrap();
        symlink(src.join("real.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid).is_err());
        fs::remove_file(src.join("assigned-clients.json")).unwrap();
        fs::hard_link(src.join("real.json"), src.join("assigned-clients.json")).unwrap();
        assert!(copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid).is_err());
        fs::remove_file(src.join("assigned-clients.json")).unwrap();
        fs::write(src.join("assigned-clients.json"), br#"{"ok":true}"#).unwrap();
        let res = copy_trust_file(&src, &dst, "assigned-clients.json", uid, gid);
        if uid == 0 {
            res.unwrap();
        } else {
            assert!(res.unwrap_err().0.contains("lchown"));
        }

        assert_eq!(slice_unit_for_uid(None), None);
        assert_eq!(slice_unit_for_uid(Some(0)), None);
        assert_eq!(
            slice_unit_for_uid(Some(980)).as_deref(),
            Some("user-980.slice")
        );
        let passwd = tmp.path().join("passwd");
        fs::write(&passwd, "root:x:0:0:r:/root:/bin/bash\nrl-seat-1:x:980:980:rubylight-seat=001122334455:/h:/usr/sbin/nologin\nrl-seat-2:x:981:981:other:/h:/bin/bash\nrl-seat-3:x:0:0:rubylight-seat=aabbccddeeff:/root:/bin/bash\n").unwrap();
        assert_eq!(
            discover_managed_accounts_from_passwd(&passwd),
            vec![("rl-seat-1".into(), 980, "001122334455".into())]
        );
    }

    #[test]
    fn dri_render_enumeration_handles_one_and_two_cards_and_excludes_card_nodes() {
        let tmp = tempfile::tempdir().unwrap();
        let dri1 = tmp.path().join("dri1");
        fs::create_dir_all(dri1.join("by-path")).unwrap();
        fs::write(dri1.join("card0"), b"").unwrap();
        fs::write(dri1.join("controlD64"), b"").unwrap();
        fs::write(dri1.join("renderD128"), b"").unwrap();
        let one = enumerate_dri_render_devices_in(&dri1);
        assert_eq!(one, vec![PathBuf::from("/dev/dri/renderD128")]);
        let drop1 = render_seat_service_dropin(
            "rl-seat-1",
            980,
            SeatSlot::new(1).unwrap(),
            Path::new("/h"),
            &[],
            Path::new("/run/e"),
            &one,
        )
        .unwrap();
        assert!(drop1.contains("DeviceAllow=/dev/dri/renderD128 rw\n"));
        assert!(!drop1.contains("card0") && !drop1.contains("char-drm"));

        let dri2 = tmp.path().join("dri2");
        fs::create_dir_all(&dri2).unwrap();
        for f in ["card0", "card1", "renderD129", "renderD128", "renderDbad"] {
            fs::write(dri2.join(f), b"").unwrap();
        }
        let two = enumerate_dri_render_devices_in(&dri2);
        assert_eq!(
            two,
            vec![
                PathBuf::from("/dev/dri/renderD128"),
                PathBuf::from("/dev/dri/renderD129"),
            ]
        );
        let drop2 = render_seat_service_dropin(
            "rl-seat-1",
            980,
            SeatSlot::new(1).unwrap(),
            Path::new("/h"),
            &[],
            Path::new("/run/e"),
            &two,
        )
        .unwrap();
        assert!(drop2.contains("DeviceAllow=/dev/dri/renderD128 rw\n"));
        assert!(drop2.contains("DeviceAllow=/dev/dri/renderD129 rw\n"));
        assert!(
            !drop2.contains("card0") && !drop2.contains("card1") && !drop2.contains("char-drm")
        );
    }

    #[test]
    fn uninstall_unmounts_all_stage_dir_mounts_before_removing_parent_without_fixed_path() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("custom-runtime");
        let stage = parent.join("stage");
        let m1 = stage.join("orphan1/lib-a/common");
        let m2 = stage.join("orphan2/lib-b/common");
        fs::create_dir_all(&m1).unwrap();
        fs::create_dir_all(&m2).unwrap();
        fs::write(parent.join("prepare.lock"), b"").unwrap();

        let mountinfo = format!(
            "10 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
             20 10 8:2 / {} ro,nosuid,nodev - ext4 /dev/sda2 rw\n\
             21 10 8:2 / {} ro,nosuid,nodev - ext4 /dev/sda2 rw\n\
             22 10 8:2 / {} ro,nosuid,nodev - ext4 /dev/sda2 rw\n",
            stage.join("orphan1").display(),
            m1.display(),
            m2.display(),
        );

        // If any unmount fails, neither stage nor its parent may be removed.
        let mut seen_fail = Vec::new();
        assert!(!cleanup_stage_dir_and_parent(&stage, &mountinfo, |p| {
            seen_fail.push(p.to_path_buf());
            false
        }));
        assert!(stage.exists() && parent.exists());
        assert_eq!(seen_fail.len(), 3);
        // Deepest mounts must be unmounted before shallower ancestors.
        assert_eq!(seen_fail[2], stage.join("orphan1"));

        // When all unmounts succeed, every stage mount is unmounted BEFORE removing stage & parent.
        let mut unmounted = Vec::new();
        assert!(cleanup_stage_dir_and_parent(&stage, &mountinfo, |p| {
            assert!(stage.exists(), "must unmount before removing stage_dir");
            unmounted.push(p.to_path_buf());
            true
        }));
        assert_eq!(unmounted.len(), 3);
        assert!(!stage.exists() && !parent.exists());
    }
}
