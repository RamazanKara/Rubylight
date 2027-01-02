//! Strict-order seat teardown, crash recovery, single-seat removal, and uninstall planning (S3).
//!
//! Enforces:
//! - Running seats are NEVER torn down by a daemon restart (`plan_crash_recovery` skips `active_units`).
//! - Strict teardown order: stop unit -> stop slice -> teardown netns/nft -> unmount stage ->
//!   remove runtime files -> delete managed user (GECOS-checked) + remove home/trust ->
//!   `daemon-reload` -> `udevadm control --reload` + `udevadm trigger --subsystem-match=input/hidraw`.

use crate::model::{Ledger, PolicyError, SeatSlot, verify_managed_account_record};
use std::path::{Path, PathBuf};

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
    pub fn seats_sock(&self) -> PathBuf { self.run_dir.join("seats.sock") }
    pub fn pads_sock(&self) -> PathBuf { self.run_dir.join("pads.sock") }
    pub fn vouched_dir(&self) -> PathBuf { self.run_dir.join("pads").join("vouched") }
    pub fn seat_env_file(&self, account: &str) -> PathBuf { self.run_dir.join("seats").join(format!("{account}.env")) }
    pub fn slice_dropin_file(&self, uid: u32) -> PathBuf {
        self.systemd_run_dir.join(format!("user-{uid}.slice.d")).join("50-rubylight-seat.conf")
    }
    pub fn service_dropin_file(&self, account: &str) -> PathBuf {
        self.systemd_run_dir.join(format!("rubylight-seat@{account}.service.d")).join("50-rubylight-seat.conf")
    }
    pub fn seat_stage_dir(&self, seat_id: &str) -> PathBuf { self.stage_dir.join(seat_id) }
    pub fn seat_data_dir(&self, seat_id: &str) -> PathBuf { self.state_dir.join("seats").join(seat_id) }
    pub fn seat_trust_dir(&self, seat_id: &str) -> PathBuf { self.state_dir.join("trust").join(seat_id) }
}

/// Ordered cleanup action executed strictly in sequence (never reordered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupAction {
    StopUnit(String),
    StopSlice(u32),
    TeardownNetns { slot: SeatSlot },
    UnmountTree(PathBuf),
    RemoveFileIfExists(PathBuf),
    RemoveDirTreeIfExists(PathBuf),
    DeleteManagedUser { account: String, seat_id: String },
    DaemonReload,
    ReloadAndTriggerUdev,
}

/// Plans crash-recovery cleanup at daemon start/restart (S3).
/// NEVER stops or touches seats present in `active_units`!
pub fn plan_crash_recovery(paths: &SeatPaths, ledger: &Ledger, active_units: &[String]) -> Vec<CleanupAction> {
    let mut actions = Vec::new();
    let any_active = !active_units.is_empty();
    let mut touched_systemd = false;

    for seat in &ledger.seats {
        let unit = format!("rubylight-seat@{}.service", seat.account);
        if active_units.contains(&unit) {
            continue;
        }
        actions.push(CleanupAction::StopUnit(format!("rubylight-seat-prepare@{}.service", seat.account)));
        if let Some(uid) = seat.uid {
            actions.push(CleanupAction::StopSlice(uid));
        }
        actions.push(CleanupAction::TeardownNetns { slot: seat.slot });
        actions.push(CleanupAction::UnmountTree(paths.seat_stage_dir(&seat.id)));
        actions.push(CleanupAction::RemoveFileIfExists(paths.seat_env_file(&seat.account)));
        actions.push(CleanupAction::RemoveFileIfExists(paths.service_dropin_file(&seat.account)));
        if let Some(uid) = seat.uid {
            actions.push(CleanupAction::RemoveFileIfExists(paths.slice_dropin_file(uid)));
        }
        touched_systemd = true;
    }

    if !any_active {
        actions.push(CleanupAction::RemoveFileIfExists(paths.pads_sock()));
        actions.push(CleanupAction::RemoveDirTreeIfExists(paths.vouched_dir()));
    }
    if touched_systemd {
        actions.push(CleanupAction::DaemonReload);
    }
    if !any_active {
        actions.push(CleanupAction::ReloadAndTriggerUdev);
    }
    actions
}

/// Plans strict-order teardown for stopping or reaping one seat (`stop` / `seat-reap`, S3).
pub fn plan_seat_stop(paths: &SeatPaths, seat_id: &str, account: &str, slot: SeatSlot, uid: u32) -> Vec<CleanupAction> {
    vec![
        CleanupAction::StopUnit(format!("rubylight-seat@{account}.service")),
        CleanupAction::StopUnit(format!("rubylight-seat-prepare@{account}.service")),
        CleanupAction::StopSlice(uid),
        CleanupAction::TeardownNetns { slot },
        CleanupAction::UnmountTree(paths.seat_stage_dir(seat_id)),
        CleanupAction::RemoveFileIfExists(paths.seat_env_file(account)),
        CleanupAction::RemoveFileIfExists(paths.service_dropin_file(account)),
        CleanupAction::RemoveFileIfExists(paths.slice_dropin_file(uid)),
        CleanupAction::DaemonReload,
    ]
}

/// Plans strict-order removal of ONE seat (`delete <seat-id>`, S3): stops -> unmounts ->
/// deletes GECOS-verified account -> removes `seats/<id>` & `trust/<id>` -> reloads systemd/udev.
pub fn plan_seat_delete(
    paths: &SeatPaths,
    seat_id: &str,
    account: &str,
    slot: SeatSlot,
    uid: Option<u32>,
    gecos: Option<&str>,
) -> Result<Vec<CleanupAction>, PolicyError> {
    let mut actions = if let Some(u) = uid {
        plan_seat_stop(paths, seat_id, account, slot, u)
    } else {
        vec![
            CleanupAction::TeardownNetns { slot },
            CleanupAction::UnmountTree(paths.seat_stage_dir(seat_id)),
        ]
    };
    if let Some(g) = gecos {
        verify_managed_account_record(account, g, seat_id)?;
        actions.push(CleanupAction::DeleteManagedUser {
            account: account.to_owned(),
            seat_id: seat_id.to_owned(),
        });
    }
    actions.push(CleanupAction::RemoveDirTreeIfExists(paths.seat_data_dir(seat_id)));
    actions.push(CleanupAction::RemoveDirTreeIfExists(paths.seat_trust_dir(seat_id)));
    actions.push(CleanupAction::DaemonReload);
    actions.push(CleanupAction::ReloadAndTriggerUdev);
    Ok(actions)
}

/// Plans full package uninstall cleanup (S3): stops all seats -> unmounts -> deletes verified
/// accounts & homes/trust -> removes ledger/owner/sockets -> reloads systemd & triggers udev.
pub fn plan_uninstall(
    paths: &SeatPaths,
    ledger: &Ledger,
    verified_gecos: &[(String, String)],
) -> Result<Vec<CleanupAction>, PolicyError> {
    let mut actions = Vec::new();
    for seat in &ledger.seats {
        let gecos = verified_gecos
            .iter()
            .find(|(a, _)| a == &seat.account)
            .map(|(_, g)| g.as_str());
        actions.extend(plan_seat_delete(
            paths,
            &seat.id,
            &seat.account,
            seat.slot,
            seat.uid,
            gecos,
        )?);
    }
    actions.push(CleanupAction::RemoveFileIfExists(paths.pads_sock()));
    actions.push(CleanupAction::RemoveFileIfExists(paths.seats_sock()));
    actions.push(CleanupAction::RemoveDirTreeIfExists(paths.vouched_dir()));
    actions.push(CleanupAction::RemoveFileIfExists(paths.state_dir.join("ledger.json")));
    actions.push(CleanupAction::RemoveFileIfExists(paths.state_dir.join("owner")));
    actions.push(CleanupAction::DaemonReload);
    actions.push(CleanupAction::ReloadAndTriggerUdev);
    Ok(actions)
}

pub fn remove_file_no_follow(path: &Path) -> std::io::Result<()> {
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
    fn daemon_restart_cleanup_preserves_running_seat_and_cleans_stopped_seat_s3() {
        let paths = SeatPaths::default();
        let mut ledger = Ledger::new(1000).unwrap();
        ledger.add_seat("001122334455".into(), "Live".into()).unwrap();
        ledger.add_seat("66778899aabb".into(), "Dead".into()).unwrap();
        ledger.seats[0].uid = Some(980);
        ledger.seats[1].uid = Some(981);

        let active = vec!["rubylight-seat@rl-seat-1.service".to_owned()];
        let plan = plan_crash_recovery(&paths, &ledger, &active);

        // Live Seat 1 MUST NOT be touched!
        assert!(!plan.contains(&CleanupAction::StopSlice(980)));
        assert!(!plan.contains(&CleanupAction::TeardownNetns { slot: SeatSlot::new(1).unwrap() }));
        assert!(!plan.contains(&CleanupAction::RemoveFileIfExists(paths.pads_sock())));
        // Stopped Seat 2 IS cleaned!
        assert!(plan.contains(&CleanupAction::StopSlice(981)));
        assert!(plan.contains(&CleanupAction::TeardownNetns { slot: SeatSlot::new(2).unwrap() }));
    }

    #[test]
    fn teardown_order_is_stop_unmount_delete_udev_and_gecos_checked_s3() {
        let paths = SeatPaths::default();
        let mut ledger = Ledger::new(1000).unwrap();
        ledger.add_seat("001122334455".into(), "P1".into()).unwrap();
        ledger.seats[0].uid = Some(980);

        // Bad GECOS refused.
        assert!(plan_uninstall(&paths, &ledger, &[("rl-seat-1".into(), "real user".into())]).is_err());

        let plan = plan_uninstall(
            &paths,
            &ledger,
            &[("rl-seat-1".into(), expected_gecos("001122334455"))],
        )
        .unwrap();
        let pos = |pred: &dyn Fn(&CleanupAction) -> bool| plan.iter().position(pred).unwrap();
        let i_stop = pos(&|a| matches!(a, CleanupAction::StopUnit(u) if u == "rubylight-seat@rl-seat-1.service"));
        let i_net = pos(&|a| matches!(a, CleanupAction::TeardownNetns { .. }));
        let i_umnt = pos(&|a| matches!(a, CleanupAction::UnmountTree(_)));
        let i_del = pos(&|a| matches!(a, CleanupAction::DeleteManagedUser { .. }));
        let i_home = pos(&|a| matches!(a, CleanupAction::RemoveDirTreeIfExists(p) if p.ends_with("001122334455")));
        let i_udev = pos(&|a| matches!(a, CleanupAction::ReloadAndTriggerUdev));
        assert!(i_stop < i_net && i_net < i_umnt && i_umnt < i_del && i_del < i_home && i_home < i_udev);
    }
}
