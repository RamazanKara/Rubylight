//! When Work changes something in Windows and when it goes back
//! ([`butterpollo_session::workstation::windows_changes`] says how). Every call here but
//! [`changed_in_windows`] comes with the setup claimed, so that there is one at a time.
use super::startup::{claim_setup, is_last, is_off};
use super::*;
use butterpollo_session::workstation::{
    setup::SetupRepairKind,
    windows_changes::{Changes, Switch, Windows},
};
#[cfg(windows)]
use std::path::Path;

type ThisPc = Box<dyn Windows + Send>;

/// What is noted for this PC. `None`: it has no Windows to change.
fn noted(h: &Shared) -> Option<Changes<ThisPc>> {
    #[cfg(test)]
    if let Some(pretend) = h.work_setup.windows.get() {
        return Some(Changes::new(pretend(), &h.directory));
    }
    #[cfg(windows)]
    let this_pc: Option<ThisPc> = Some(Box::new(workstation::changes::ThisPc::default()));
    #[cfg(not(windows))]
    let this_pc: Option<ThisPc> = None;
    Some(Changes::new(this_pc?, &h.directory))
}

/// The switches that Rubylight changed for Work, and puts back when it is turned off.
pub fn changed_in_windows(h: &Shared) -> Vec<Switch> {
    noted(h).map(|noted| noted.made()).unwrap_or_default()
}

/// For the uninstaller, once the host has ended: Work won't run again, so its changes go back now.
/// Names what is still to do, such as the clipboard of somebody who is not signed in.
#[cfg(windows)]
pub fn put_back_for_good(directory: &Path) -> std::io::Result<Vec<Switch>> {
    let this_pc = workstation::changes::ThisPc {
        own_session: super::startup::noted(directory),
    };
    let noted = Changes::new(this_pc, directory);
    noted.undo_once_off(true)?;
    if let Err(error) = noted.put_back() {
        tracing::warn!(%error, "not everything that Work changed in Windows could be put back");
    }
    Ok(noted.made())
}

/// What a press of `repair` changes in Windows. `named` is what the page showed for it.
pub(super) fn of_repair(repair: Option<SetupRepairKind>, named: &[Switch]) -> Vec<Switch> {
    match repair {
        Some(SetupRepairKind::EnableChildSessions) => vec![Switch::ChildSessions],
        Some(SetupRepairKind::DisableClipboardSync) => {
            vec![Switch::ClipboardHistory, Switch::ClipboardSync]
        }
        Some(SetupRepairKind::ChangeWindows) => named.to_vec(),
        _ => vec![],
    }
}

pub(super) fn make(h: &Shared, switches: &[Switch]) -> std::result::Result<(), &'static str> {
    let Some(noted) = noted(h) else {
        return Ok(());
    };
    for &switch in switches {
        let changed = noted.make(&[switch]).map_err(|error| {
            tracing::warn!(%error, ?switch, "Windows could not be changed for Work");
            match switch {
                Switch::ChildSessions => "Windows could not enable child sessions. Check the installed service and Windows edition.",
                Switch::RemoteDesktop => "Windows did not switch on Remote Desktop. Switch it on in the Windows settings under System, Remote Desktop.",
                Switch::ClipboardHistory | Switch::ClipboardSync => "Open Windows Settings, System, Clipboard. Turn off history and sync for the signed-in account.",
            }
        })?;
        // Windows passes a sign-in on only if it allowed this before.
        if changed.contains(&Switch::ChildSessions) {
            h.work_setup.sign_out.store(true, Ordering::Release);
        }
    }
    Ok(())
}

/// Before `policy` is saved over `existing`, and with `saved: false` if that failed.
pub(super) fn before_saving(
    h: &Shared,
    existing: Option<&WorkstationProvisioning>,
    policy: &WorkstationProvisioning,
    saved: bool,
) {
    let was_on = existing.is_some_and(|existing| existing.enabled);
    // A draft of a setup that was never on changes nothing here.
    if !was_on && !policy.enabled {
        return;
    }
    let off = saved && !policy.enabled;
    if let Some(Err(error)) = noted(h).map(|noted| noted.undo_once_off(off)) {
        tracing::warn!(%error, "what Work changed in Windows could not be marked to go back");
    }
}

/// Once when the host starts, before its first check.
pub(super) fn recover(h: &Shared) {
    let on = provisioning(h).map_or(true, |policy| policy.enabled);
    if let Some(Err(error)) = noted(h).map(|noted| noted.recover(on)) {
        tracing::warn!(%error, "what Work changed in Windows could not be looked at yet");
    }
}

/// After `check` found Work off, and its session is gone: Windows gets back what was changed. The
/// settings of somebody who is not at the PC wait for them.
pub(super) fn put_back(h: &Shared, check: u64) {
    if !is_off(h) || put_back_now(h) {
        return;
    }
    let host = h.clone();
    let waits = std::thread::Builder::new()
        .name("work-put-back".into())
        .spawn(move || {
            loop {
                for _ in 0..30 {
                    std::thread::sleep(Duration::from_secs(1));
                    if !is_last(&host, check) {
                        return;
                    }
                }
                let Ok(_claimed) = claim_setup(&host, None) else {
                    continue;
                };
                if !is_last(&host, check) || put_back_now(&host) {
                    return;
                }
            }
        });
    if let Err(error) = waits {
        tracing::warn!(%error, "the rest goes back when the host starts again");
    }
}

/// Whether nothing is left to do.
fn put_back_now(h: &Shared) -> bool {
    let Some(noted) = noted(h) else {
        return true;
    };
    let over = noted.put_back().unwrap_or_else(|error| {
        tracing::warn!(%error, "not everything that Work changed in Windows could be put back yet");
        false
    });
    if !noted.made().contains(&Switch::ChildSessions) {
        h.work_setup.sign_out.store(false, Ordering::Release);
    }
    over
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::super::startup::{NoBrowser, configure, start};
    use super::*;
    use butterpollo_session::workstation::{setup, windows_changes::Stands};
    use std::{io, net::Ipv4Addr, sync::LazyLock};

    type Standing = Vec<(Switch, Option<u32>)>;
    /// One Windows for the one test that uses it: what stands there, by switch.
    static STANDS: LazyLock<Mutex<Standing>> = LazyLock::new(|| {
        Mutex::new(vec![
            (Switch::ChildSessions, Some(0)),
            (Switch::RemoteDesktop, Some(1)),
            (Switch::ClipboardHistory, Some(1)),
            (Switch::ClipboardSync, None),
        ])
    });

    struct Pretend;
    impl Windows for Pretend {
        fn stands(&self, switch: Switch, _: Option<&str>) -> io::Result<Stands> {
            let stands = STANDS.lock().unwrap();
            Ok(Stands::At(
                stands.iter().find(|(other, _)| *other == switch).unwrap().1,
            ))
        }
        fn set(&self, switch: Switch, _: Option<&str>, value: Option<u32>) -> io::Result<()> {
            let mut stands = STANDS.lock().unwrap();
            stands
                .iter_mut()
                .find(|(other, _)| *other == switch)
                .unwrap()
                .1 = value;
            Ok(())
        }
        fn account(&self) -> io::Result<String> {
            Ok("ann".into())
        }
        fn reachable(&self) -> Option<bool> {
            Some(false)
        }
        fn in_use(&self, _: Switch) -> io::Result<bool> {
            Ok(false)
        }
    }

    /// From the first press over a restart to "Turn off Work", with the host's own functions.
    #[test]
    fn windows_is_changed_by_the_press_kept_over_a_restart_and_put_back_with_work() {
        use crate::state::test_support::Fixture;
        let now = || STANDS.lock().unwrap().clone();
        let settled = |host: &Shared| {
            let until = Instant::now() + Duration::from_secs(20);
            while host.work_setup.busy.load(Ordering::Acquire) {
                assert!(Instant::now() < until, "the check did not end");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let begin = |host: &Shared| {
            assert!(host.work_setup.windows.set(|| Box::new(Pretend)).is_ok());
            start(host, Ipv4Addr::LOCALHOST.into(), Arc::new(NoBrowser));
            settled(host);
        };
        let before = now();
        let folder = std::fs::canonicalize(Fixture::profile()).unwrap();
        let first = Fixture::load(folder.clone());
        begin(&first.host);
        let all = [
            Switch::ChildSessions,
            Switch::RemoteDesktop,
            Switch::ClipboardHistory,
            Switch::ClipboardSync,
        ];
        make(&first.host, &all).unwrap();
        assert!(first.host.work_setup.sign_out.load(Ordering::Acquire));
        let for_work = now();
        assert_ne!(for_work, before);
        // A draft while Work is still off, and the restart after the sign-out.
        let mut policy = WorkstationProvisioning::default();
        configure(&first.host, Some(policy.clone()), None, None).unwrap();
        settled(&first.host);
        assert_eq!(now(), for_work);

        policy.enabled = true;
        // Its check ends before it opens anything: no program is approved.
        setup::save_provisioning(&first.host.directory, &policy).unwrap();
        let second = Fixture::load(folder);
        let host = &second.host;
        begin(host);
        assert_eq!(now(), for_work);
        assert_eq!(changed_in_windows(host), all);

        policy.enabled = false;
        configure(host, Some(policy), None, None).unwrap();
        settled(host);
        assert_eq!(now(), before);
        assert!(changed_in_windows(host).is_empty());
    }

    #[test]
    fn a_press_changes_what_it_named_and_an_earlier_console_what_it_always_did() {
        use SetupRepairKind::*;
        let named = [Switch::RemoteDesktop];
        assert_eq!(of_repair(Some(ChangeWindows), &named), named);
        assert_eq!(
            of_repair(Some(EnableChildSessions), &[]),
            [Switch::ChildSessions]
        );
        assert_eq!(of_repair(Some(DisableClipboardSync), &[]).len(), 2);
        assert!(of_repair(Some(RevalidatePolicy), &named).is_empty());
        assert!(of_repair(None, &named).is_empty());
    }
}
