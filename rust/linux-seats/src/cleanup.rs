//! Deterministic crash-recovery and uninstall clean-up planning (finding D5).
//!
//! Ensures neither a daemon `SIGKILL` crash nor package uninstall can leave behind stale
//! `pads.sock`, stale `vouched/*` entries, orphaned staging mounts, lingering slice BPF
//! rules, or stray systemd drop-ins that would disturb an ordinary single-player Linux host.

use crate::model::{Ledger, PolicyError, verify_managed_account_record};
use std::path::{Path, PathBuf};

/// Runtime and persistent paths managed by `rubylight-seats`.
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
    pub fn seats_sock(&self) -> PathBuf {
        self.run_dir.join("seats.sock")
    }
    pub fn pads_sock(&self) -> PathBuf {
        self.run_dir.join("pads.sock")
    }
    pub fn vouched_dir(&self) -> PathBuf {
        self.run_dir.join("pads").join("vouched")
    }
    pub fn seat_env_file(&self, account: &str) -> PathBuf {
        self.run_dir.join("seats").join(format!("{account}.env"))
    }
    pub fn slice_dropin_file(&self, uid: u32) -> PathBuf {
        self.systemd_run_dir
            .join(format!("user-{uid}.slice.d"))
            .join("50-rubylight-seat.conf")
    }
    pub fn service_dropin_file(&self, account: &str) -> PathBuf {
        self.systemd_run_dir
            .join(format!("rubylight-seat@{account}.service.d"))
            .join("50-rubylight-seat.conf")
    }
    pub fn seat_stage_dir(&self, seat_id: &str) -> PathBuf {
        self.stage_dir.join(seat_id)
    }
}

/// Ordered cleanup action produced by pure planning so it is testable without root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupAction {
    StopUnit(String),
    TerminateUser(String),
    DetachSliceBpf { uid: u32 },
    UnmountTree(PathBuf),
    RemoveFileIfExists(PathBuf),
    RemoveDirTreeIfExists(PathBuf),
    DeleteManagedUser { account: String, seat_id: String },
    DaemonReload,
    ReloadUdevInputHidraw,
}

/// Plans crash-recovery cleanup at daemon startup or after an unclean shutdown (D5).
/// Removes stale `pads.sock`, stale `vouched/` records, and any orphaned runtime drop-ins/stages
/// for seats that are not running.
pub fn plan_crash_recovery(paths: &SeatPaths, ledger: &Ledger, active_units: &[String]) -> Vec<CleanupAction> {
    let mut actions = Vec::new();
    let any_active = !active_units.is_empty();
    if !any_active {
        actions.push(CleanupAction::RemoveFileIfExists(paths.pads_sock()));
        actions.push(CleanupAction::RemoveDirTreeIfExists(paths.vouched_dir()));
    }
    let mut touched_systemd = false;
    for seat in &ledger.seats {
        let unit = format!("rubylight-seat@{}.service", seat.account);
        if active_units.contains(&unit) {
            continue;
        }
        if let Some(uid) = seat.uid {
            actions.push(CleanupAction::DetachSliceBpf { uid });
            actions.push(CleanupAction::RemoveFileIfExists(
                paths.slice_dropin_file(uid),
            ));
        }
        actions.push(CleanupAction::UnmountTree(paths.seat_stage_dir(&seat.id)));
        actions.push(CleanupAction::RemoveFileIfExists(
            paths.seat_env_file(&seat.account),
        ));
        actions.push(CleanupAction::RemoveFileIfExists(
            paths.service_dropin_file(&seat.account),
        ));
        touched_systemd = true;
    }
    if touched_systemd {
        actions.push(CleanupAction::DaemonReload);
    }
    if !any_active {
        actions.push(CleanupAction::ReloadUdevInputHidraw);
    }
    actions
}

/// Plans full teardown for a single seat stop (`seat-reap`).
pub fn plan_seat_stop(paths: &SeatPaths, seat_id: &str, account: &str, uid: u32) -> Vec<CleanupAction> {
    vec![
        CleanupAction::StopUnit(format!("rubylight-seat@{account}.service")),
        CleanupAction::TerminateUser(account.to_owned()),
        CleanupAction::DetachSliceBpf { uid },
        CleanupAction::UnmountTree(paths.seat_stage_dir(seat_id)),
        CleanupAction::RemoveFileIfExists(paths.seat_env_file(account)),
        CleanupAction::RemoveFileIfExists(paths.service_dropin_file(account)),
        CleanupAction::RemoveFileIfExists(paths.slice_dropin_file(uid)),
        CleanupAction::DaemonReload,
    ]
}

/// Plans full package uninstall cleanup (D5): leaves zero residue on the PC.
/// Requires verified `(account, gecos, seat_id)` tuples so non-seat accounts are NEVER deleted.
pub fn plan_uninstall(
    paths: &SeatPaths,
    ledger: &Ledger,
    verified_gecos: &[(String, String)],
) -> Result<Vec<CleanupAction>, PolicyError> {
    let mut actions = Vec::new();
    for seat in &ledger.seats {
        actions.push(CleanupAction::StopUnit(format!(
            "rubylight-seat@{}.service",
            seat.account
        )));
        actions.push(CleanupAction::TerminateUser(seat.account.clone()));
        if let Some(uid) = seat.uid {
            actions.push(CleanupAction::DetachSliceBpf { uid });
            actions.push(CleanupAction::RemoveFileIfExists(
                paths.slice_dropin_file(uid),
            ));
        }
        actions.push(CleanupAction::UnmountTree(paths.seat_stage_dir(&seat.id)));
        actions.push(CleanupAction::RemoveFileIfExists(
            paths.seat_env_file(&seat.account),
        ));
        actions.push(CleanupAction::RemoveFileIfExists(
            paths.service_dropin_file(&seat.account),
        ));
        if let Some((_, gecos)) = verified_gecos.iter().find(|(a, _)| a == &seat.account) {
            verify_managed_account_record(&seat.account, gecos, &seat.id)?;
            actions.push(CleanupAction::DeleteManagedUser {
                account: seat.account.clone(),
                seat_id: seat.id.clone(),
            });
        }
    }
    actions.push(CleanupAction::RemoveFileIfExists(paths.pads_sock()));
    actions.push(CleanupAction::RemoveFileIfExists(paths.seats_sock()));
    actions.push(CleanupAction::RemoveDirTreeIfExists(paths.vouched_dir()));
    actions.push(CleanupAction::DaemonReload);
    actions.push(CleanupAction::ReloadUdevInputHidraw);
    Ok(actions)
}

/// Executes filesystem-only cleanup actions safely within a tempdir or container root.
pub fn apply_fs_cleanup(actions: &[CleanupAction]) -> std::io::Result<()> {
    for action in actions {
        match action {
            CleanupAction::RemoveFileIfExists(p) => remove_file_no_follow(p)?,
            CleanupAction::RemoveDirTreeIfExists(p) if p.exists() && !p.is_symlink() => {
                std::fs::remove_dir_all(p)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn remove_file_no_follow(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::expected_gecos;

    #[test]
    fn crash_recovery_clears_stale_pads_sock_vouched_dropins_and_reloads_udev_d5() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = SeatPaths {
            state_dir: tmp.path().join("var"),
            run_dir: tmp.path().join("run"),
            stage_dir: tmp.path().join("stage"),
            systemd_run_dir: tmp.path().join("systemd"),
        };
        std::fs::create_dir_all(paths.vouched_dir()).unwrap();
        std::fs::write(paths.pads_sock(), b"").unwrap();
        std::fs::write(paths.vouched_dir().join("rubylight-seat_stale"), b"rl-seat-1").unwrap();
        let env = paths.seat_env_file("rl-seat-1");
        std::fs::create_dir_all(env.parent().unwrap()).unwrap();
        std::fs::write(&env, b"RUBYLIGHT_SEAT_PAD_TOKEN=dead").unwrap();

        let mut ledger = Ledger::new(1000).unwrap();
        ledger.add_seat("001122334455".into(), "Guest".into()).unwrap();
        ledger.seats[0].uid = Some(980);

        let plan = plan_crash_recovery(&paths, &ledger, &[]);
        assert!(plan.contains(&CleanupAction::RemoveFileIfExists(paths.pads_sock())));
        assert!(plan.contains(&CleanupAction::RemoveDirTreeIfExists(paths.vouched_dir())));
        assert!(plan.contains(&CleanupAction::DetachSliceBpf { uid: 980 }));
        assert!(plan.contains(&CleanupAction::ReloadUdevInputHidraw));

        apply_fs_cleanup(&plan).unwrap();
        assert!(!paths.pads_sock().exists());
        assert!(!paths.vouched_dir().exists());
        assert!(!env.exists());
    }

    #[test]
    fn uninstall_refuses_to_delete_account_with_mismatched_gecos_d5() {
        let paths = SeatPaths::default();
        let mut ledger = Ledger::new(1000).unwrap();
        ledger.add_seat("001122334455".into(), "Player 2".into()).unwrap();
        ledger.seats[0].uid = Some(980);

        let bad = vec![("rl-seat-1".to_owned(), "Not a seat".to_owned())];
        assert!(plan_uninstall(&paths, &ledger, &bad).is_err());

        let good = vec![("rl-seat-1".to_owned(), expected_gecos("001122334455"))];
        let plan = plan_uninstall(&paths, &ledger, &good).unwrap();
        assert!(plan.contains(&CleanupAction::DeleteManagedUser {
            account: "rl-seat-1".into(),
            seat_id: "001122334455".into(),
        }));
        assert!(plan.contains(&CleanupAction::ReloadUdevInputHidraw));
    }
}
