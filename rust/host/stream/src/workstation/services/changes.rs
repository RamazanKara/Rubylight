//! When Work changes something in Windows and when it goes back
//! ([`butterpollo_session::workstation::windows_changes`] says how). Every call here but
//! [`changed_in_windows`] comes with the setup claimed, so that there is one at a time.
use super::startup::{claim_setup, is_last, is_off};
use super::*;
use butterpollo_session::workstation::{
    setup::SetupRepairKind,
    windows_changes::{Changes, Switch, Windows},
};
use std::io;
#[cfg(windows)]
use std::path::Path;

type ThisPc = Box<dyn Windows + Send>;

/// The same prerequisites apply to an offer, a direct repair and a real start.
/// Undo deliberately has none of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowsRequirement {
    Version,
    Edition,
    Service,
    CheckingEncoder,
    Encoder,
}

pub fn windows_requirement(
    build: Option<u32>,
    edition: Option<workstation::Edition>,
    service: bool,
    encoder: Option<&str>,
) -> Option<WindowsRequirement> {
    use WindowsRequirement::*;
    use workstation::Edition as Sku;
    if !matches!(build, Some(10240..)) {
        Some(Version)
    } else if !matches!(edition, Some(Sku::Pro | Sku::Education | Sku::Enterprise)) {
        Some(Edition)
    } else if !service {
        Some(Service)
    } else {
        match encoder {
            None => Some(CheckingEncoder),
            Some("qsv" | "amf" | "nvenc") => None,
            Some(_) => Some(Encoder),
        }
    }
}

/// Read the existing probe. Opening the page must never start another one.
pub fn work_encoder(h: &Shared) -> Option<&'static str> {
    if h.probing_codecs.load(Ordering::Acquire) {
        None
    } else if h
        .encoder_probe_error
        .lock()
        .is_ok_and(|error| error.is_none())
    {
        h.probed_encoder.lock().ok().map(|encoder| *encoder)
    } else {
        Some("")
    }
}

#[cfg(any(windows, test))]
pub(super) fn check_windows(h: &Shared) -> std::result::Result<(), &'static str> {
    use WindowsRequirement::*;
    #[cfg(test)]
    let pretend = h.work_setup.windows.get().is_some();
    #[cfg(not(test))]
    let pretend = false;
    let (build, edition, service) = if pretend {
        (Some(26100), Some(workstation::Edition::Pro), true)
    } else {
        #[cfg(windows)]
        {
            (
                workstation::windows_build(),
                workstation::windows_edition(),
                workstation::changes::installed(),
            )
        }
        #[cfg(not(windows))]
        {
            return Err(super::startup::NOT_INSTALLED);
        }
    };
    match windows_requirement(build, edition, service, work_encoder(h)) {
        None => Ok(()),
        Some(Version) => Err("The second desktop needs Windows 10 or 11."),
        Some(Edition) => Err(super::startup::EDITION),
        Some(Service) => Err(super::startup::NOT_INSTALLED),
        Some(CheckingEncoder) => Err("Rubylight is still checking the video encoder."),
        Some(Encoder) => Err(
            "No supported hardware encoder passed the host probe. Check the GPU driver and encoder settings.",
        ),
    }
}

/// What is noted for this PC. `None`: it has no Windows to change.
fn noted(h: &Shared) -> io::Result<Option<Changes<ThisPc>>> {
    #[cfg(test)]
    if let Some(pretend) = h.work_setup.windows.get() {
        return Ok(Some(Changes::new(pretend(), &h.directory)));
    }
    #[cfg(windows)]
    if butterpollo_win_io::process::is_system() {
        let pc: ThisPc = Box::new(workstation::changes::ThisPc::open(&h.directory)?);
        return Ok(Some(Changes::new(pc, &h.directory)));
    }
    #[cfg(not(any(windows, test)))]
    let _ = h;
    Ok(None)
}

fn writing(h: &Shared) -> std::sync::RwLockWriteGuard<'_, ()> {
    // The lock protects no in-memory state. Each attempt reopens and validates the file.
    h.work_setup
        .windows_note
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The switches that Rubylight changed for Work, and puts back when it is turned off.
pub fn changed_in_windows(h: &Shared) -> io::Result<Vec<Switch>> {
    use std::sync::TryLockError;
    // Give the last rename or deletion a chance to finish. A slow Windows
    // operation can outlast this request. Then the next status poll takes over.
    let mut retries = 4;
    let _reading = loop {
        match h.work_setup.windows_note.try_read() {
            Ok(guard) => break guard,
            Err(TryLockError::WouldBlock) if retries > 0 => {
                retries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
            Err(TryLockError::Poisoned(error)) => break error.into_inner(),
        }
    };
    match noted(h)? {
        Some(noted) => noted.made(),
        None => Ok(vec![]),
    }
}

const FIREWALL_UNKNOWN: &str =
    "Rubylight left Remote Desktop on because it couldn’t check the firewall.";

/// For the uninstaller, once the host has ended. Never infer ownership of a session from a journal.
#[cfg(windows)]
pub fn put_back_for_good(directory: &Path) -> io::Result<Option<&'static str>> {
    if !workstation::supervisor::setup::policy_exists(directory).map_err(io::Error::other)? {
        return Ok(None);
    }
    let changes = Changes::new(workstation::changes::ThisPc::open(directory)?, directory);
    changes.uninstall()?;
    Ok(changes.firewall_unknown().then_some(FIREWALL_UNKNOWN))
}

pub const NOTE_ERROR: &str = "Rubylight can’t check what it changed in Windows. Check the settings folder and available disk space.";

fn note_error(error: io::Error) -> &'static str {
    tracing::warn!(%error, "cannot use the note of Windows changes for Work");
    NOTE_ERROR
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
    if switches.is_empty() {
        return Ok(());
    }
    #[cfg(any(windows, test))]
    check_windows(h)?;
    let _writing = writing(h);
    let Some(noted) = noted(h).map_err(note_error)? else {
        return Err(
            "Second desktop requires a verified Windows Pro, Education, or Enterprise edition.",
        );
    };
    for &switch in switches {
        let changed = noted.make(&[switch]).map_err(|error| {
            tracing::warn!(%error, ?switch, "Windows could not be changed for Work");
            if error.kind() == io::ErrorKind::InvalidData {
                return NOTE_ERROR;
            }
            match switch {
                Switch::ChildSessions => "Windows could not enable child sessions. Check the installed service and Windows edition.",
                Switch::RemoteDesktop => "Windows did not switch on Remote Desktop. Switch it on in the Windows settings under System, Remote Desktop.",
                Switch::ClipboardHistory | Switch::ClipboardSync => "Open Windows Settings, System, Clipboard. Turn off history and sync for the signed-in account.",
            }
        })?;
        if changed.contains(&Switch::RemoteDesktop) {
            h.warnings.clear("work_firewall");
        }
    }
    Ok(())
}

/// Mark the transition to off before saving, and retract the mark if the save fails.
/// Turning on must leave a pending restore alone until the new policy is on disk.
pub(super) fn before_saving(
    h: &Shared,
    existing: Option<&WorkstationProvisioning>,
    policy: &WorkstationProvisioning,
    saving: bool,
) -> std::result::Result<(), &'static str> {
    if !policy.enabled && existing.is_some_and(|p| p.enabled) {
        mark_for_restore(h, saving)?;
    }
    Ok(())
}

pub(super) fn mark_for_restore(h: &Shared, undo: bool) -> std::result::Result<(), &'static str> {
    let _writing = writing(h);
    if let Some(noted) = noted(h).map_err(note_error)? {
        noted.undo_once_off(undo).map_err(note_error)?;
    }
    Ok(())
}

/// Once when the host starts, before its first check.
pub(super) fn recover(h: &Shared) {
    let on = provisioning(h).map_or(true, |policy| policy.enabled);
    let _writing = writing(h);
    if let Err(error) = noted(h).and_then(|note| note.map(|n| n.recover(on)).transpose()) {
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
    let _writing = writing(h);
    let noted = match noted(h) {
        Ok(Some(noted)) => noted,
        Ok(None) => return true,
        Err(error) => {
            note_error(error);
            return false;
        }
    };
    let over = noted.put_back().unwrap_or_else(|error| {
        tracing::warn!(%error, "not everything that Work changed in Windows could be put back yet");
        false
    });
    if noted.firewall_unknown() {
        h.warnings.set("work_firewall", FIREWALL_UNKNOWN);
    }
    over
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::super::startup::{NoBrowser, configure, start};
    use super::*;
    use butterpollo_session::workstation::{setup, windows_changes::Stands};
    use std::{net::Ipv4Addr, sync::LazyLock};

    type Standing = Vec<(Switch, Option<u32>)>;
    /// One Windows for the tests that change it, one after the other ([`alone`]): what stands there, by switch.
    static STANDS: LazyLock<Mutex<Standing>> = LazyLock::new(|| {
        Mutex::new(vec![
            (Switch::ChildSessions, Some(0)),
            (Switch::RemoteDesktop, Some(1)),
            (Switch::ClipboardHistory, Some(1)),
            (Switch::ClipboardSync, None),
        ])
    });

    /// Held by every test that uses [`Pretend`]: `cargo test` runs them side by side in one process.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|failed| failed.into_inner())
    }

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

    #[test]
    fn recovery_finishes_before_the_console_can_change_windows() {
        let _alone = alone();
        use crate::state::test_support::Fixture;
        thread_local! {
            static STARTING: std::cell::RefCell<Option<Shared>> = const { std::cell::RefCell::new(None) };
        }
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        STARTING.set(Some(f.host.clone()));
        assert!(
            f.host
                .work_setup
                .windows
                .set(|| {
                    if let Some(host) = STARTING.take() {
                        let refusal = configure(&host, None, None, Some(u64::MAX)).unwrap_err();
                        assert!(refusal.contains("still starting"), "{refusal}");
                    }
                    Box::new(Pretend)
                })
                .is_ok()
        );
        start(&f.host, Ipv4Addr::LOCALHOST.into(), Arc::new(NoBrowser));
        assert!(STARTING.take().is_none());
    }

    #[test]
    fn status_during_restore_waits_for_the_note_instead_of_reporting_damage() {
        let _alone = alone();
        use crate::state::test_support::Fixture;
        thread_local! {
            static DURING_RESTORE: std::cell::RefCell<Option<Shared>> = const { std::cell::RefCell::new(None) };
        }
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let h = &f.host;
        assert!(
            h.work_setup
                .windows
                .set(|| {
                    if let Some(host) = DURING_RESTORE.take() {
                        assert_eq!(
                            changed_in_windows(&host).unwrap_err().kind(),
                            io::ErrorKind::WouldBlock
                        );
                    }
                    Box::new(Pretend)
                })
                .is_ok()
        );
        make(h, &[Switch::RemoteDesktop]).unwrap();
        noted(h).unwrap().unwrap().undo_once_off(true).unwrap();
        DURING_RESTORE.set(Some(h.clone()));
        assert!(put_back_now(h));
        assert!(DURING_RESTORE.take().is_none());
        assert!(changed_in_windows(h).unwrap().is_empty());
    }

    #[test]
    fn interrupted_or_failed_turn_on_keeps_the_pending_restore() {
        let _alone = alone();
        use crate::state::test_support::Fixture;
        for failed in [false, true] {
            let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
            let h = &f.host;
            assert!(h.work_setup.windows.set(|| Box::new(Pretend)).is_ok());
            let off = WorkstationProvisioning::default();
            let on = WorkstationProvisioning {
                enabled: true,
                ..Default::default()
            };
            let note = noted(h).unwrap().unwrap();
            make(h, &[Switch::RemoteDesktop]).unwrap();
            note.undo_once_off(true).unwrap();
            before_saving(h, Some(&off), &on, true).unwrap();
            if failed {
                before_saving(h, Some(&off), &on, false).unwrap();
            }
            note.recover(false).unwrap();
            assert!(note.put_back().unwrap());
            assert!(note.made().unwrap().is_empty());
        }
    }

    #[test]
    fn cannot_save_work_as_off_if_the_note_cannot_be_marked() {
        let _alone = alone();
        use crate::state::test_support::Fixture;
        use butterpollo_session::workstation::windows_changes::NOTE;
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let host = &f.host;
        assert!(host.work_setup.windows.set(|| Box::new(Pretend)).is_ok());
        let mut policy = WorkstationProvisioning {
            enabled: true,
            ..Default::default()
        };
        setup::save_provisioning(&host.directory, &policy).unwrap();
        start(host, Ipv4Addr::LOCALHOST.into(), Arc::new(NoBrowser));
        let until = Instant::now() + Duration::from_secs(20);
        while host.work_setup.busy.load(Ordering::Acquire) {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::create_dir(host.directory.join(NOTE)).unwrap();
        policy.enabled = false;
        assert!(configure(host, Some(policy), None, None).is_err());
        assert!(provisioning(host).unwrap().enabled);
    }

    #[test]
    fn only_a_supported_installed_host_may_change_windows() {
        use workstation::Edition::*;
        let supported = |build, edition, service| {
            windows_requirement(build, edition, service, Some("amf")).is_none()
        };
        let pro = Some(Pro);
        assert!(supported(Some(10240), pro, true));
        assert!(!supported(Some(9600), pro, true));
        assert!(!supported(None, pro, true));
        assert!(!supported(Some(26100), None, true));
        assert!(!supported(Some(26100), Some(Home), true));
        assert!(!supported(Some(26100), pro, false));
    }

    #[test]
    fn a_missing_encoder_blocks_direct_repairs_but_never_undo() {
        let _alone = alone();
        use crate::state::test_support::Fixture;
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let h = &f.host;
        assert!(h.work_setup.windows.set(|| Box::new(Pretend)).is_ok());
        *h.probed_encoder.lock().unwrap() = "";
        assert!(make(h, &[Switch::RemoteDesktop]).is_err());
        assert!(changed_in_windows(h).unwrap().is_empty());
        *h.probed_encoder.lock().unwrap() = "amf";
        make(h, &[Switch::RemoteDesktop]).unwrap();
        *h.probed_encoder.lock().unwrap() = "";
        let note = noted(h).unwrap().unwrap();
        note.undo_once_off(true).unwrap();
        assert!(note.put_back().unwrap());
        assert!(changed_in_windows(h).unwrap().is_empty());
    }

    /// From the first press over a restart to "Turn off Work", with the host's own functions.
    #[test]
    fn windows_is_changed_by_the_press_kept_over_a_restart_and_put_back_with_work() {
        let _alone = alone();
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
        let for_work = now();
        assert_ne!(for_work, before);
        // A draft while Work is still off, and a restart.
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
        assert_eq!(changed_in_windows(host).unwrap(), all);

        policy.enabled = false;
        configure(host, Some(policy), None, None).unwrap();
        settled(host);
        assert_eq!(now(), before);
        assert!(changed_in_windows(host).unwrap().is_empty());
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
