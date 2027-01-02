//! Coming back after Windows moved the console to another session: a device returns by itself
//! only to the sign-in screen or to the account it streamed before.
//!
//! The host that ends asks [`comes_back`] before it tells a client so, and leaves the next host
//! a [`Note`]: only that one can see who signs in there. It holds the device's launch to the
//! note ([`Returned`]) and ends its stream once somebody else signs in.
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Whose Windows session it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The sign-in screen.
    Nobody,
    /// An account Windows signs in for a moment by itself, as for "I forgot my PIN".
    Windows,
    /// The account's SID.
    Account(String),
    /// Windows did not say.
    Unknown,
}

impl Owner {
    /// The owner of a session somebody is signed in to; `local`: an account of this PC.
    pub fn signed_in(sid: String, name: &str, local: bool) -> Self {
        if local && windows_own(name) {
            Self::Windows
        } else {
            Self::Account(sid)
        }
    }
    /// For the log, which never names an account.
    pub fn kind(&self, before: Option<&str>) -> &'static str {
        match self {
            Self::Nobody => "nobody",
            Self::Windows => "Windows' own account",
            Self::Account(_) if is_other(before, self) => "another account",
            Self::Account(_) => "the same account",
            Self::Unknown => "unknown",
        }
    }
}

/// The local accounts Windows makes for its own sign-in steps: `defaultuser0`, `defaultuser1`,
/// `defaultuser100000` and `WsiAccount`. Making one of these takes an administrator.
fn windows_own(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "wsiaccount"
        || name
            .strip_prefix("defaultuser")
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// A device counts as in use this long after its last input.
pub const IN_USE: Duration = Duration::from_secs(120);

/// Whether a device whose stream ends with the old session may come back by itself. An owner that
/// can't be read passes: the next host asks again before it shows anything.
pub fn comes_back(before: Option<&str>, next: &Owner, last_input: Option<Duration>) -> bool {
    last_input.is_some_and(|ago| ago <= IN_USE) && !is_other(before, next)
}

/// Whether somebody other than `before` is signed in. With nobody signed in before, everybody is.
pub fn is_other(before: Option<&str>, owner: &Owner) -> bool {
    matches!(owner, Owner::Account(sid) if before != Some(sid.as_str()))
}

/// What a session switch means for one stream it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Something else ends the stream.
    No,
    ComesBack,
    /// Another account is there now, or nobody used the device.
    StaysAway,
}

/// The account a device came back for by itself; `None`: nobody was signed in before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Returned(pub Option<String>);

impl Returned {
    /// Whether `owner` ends what the device came back to.
    pub fn ends_for(&self, owner: &Owner) -> bool {
        is_other(self.0.as_deref(), owner)
    }
}

/// How long the next host holds a device to the note: longer than a client's reconnect tries.
pub const NOTE_LIFE: Duration = Duration::from_secs(120);

/// How long an intentional "Switch user" reserves the Windows sign-in screen for the
/// requesting device before returning to normal sign-in screen behavior.
pub const SWITCH_LIFE: Duration = Duration::from_secs(5 * 60);

/// An intentional "Switch user" request written before disconnecting the console to Winlogon.
/// Timed against monotonic boot uptime (`boot_uptime_s` .. `until_uptime_s`) so NTP wall-clock
/// steps never cancel or extend the reservation and a PC restart ends it immediately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentionalSwitch {
    /// The requesting device's UUID (`device_uuid`), or empty when started from the local console.
    pub initiator: String,
    /// Monotonic seconds since boot when the switch began.
    pub boot_uptime_s: u64,
    /// Monotonic seconds since boot when the reservation expires (`boot_uptime_s + SWITCH_LIFE`).
    pub until_uptime_s: u64,
}

impl IntentionalSwitch {
    /// Active iff the PC has not rebooted (`uptime_s >= boot_uptime_s`) and the five-minute
    /// monotonic window has not elapsed (`uptime_s < until_uptime_s`).
    pub fn is_active_at(&self, uptime_s: u64) -> bool {
        uptime_s >= self.boot_uptime_s && uptime_s < self.until_uptime_s
    }
    /// Whether this PC appears to have rebooted since the switch began.
    pub fn rebooted_at(&self, uptime_s: u64) -> bool {
        uptime_s < self.boot_uptime_s
    }
    /// Only the requesting device may stream Winlogon; a console-initiated switch
    /// (`initiator.is_empty()`) opens Winlogon to NO remote device.
    pub fn allows_device(&self, device: &str) -> bool {
        !self.initiator.is_empty() && self.initiator == device
    }
    pub fn remaining_secs(&self, uptime_s: u64) -> u64 {
        self.until_uptime_s.saturating_sub(uptime_s)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    device: String,
    account: Option<String>,
    /// Unix time, in seconds.
    at: u64,
}

/// The note from one host to the next in the profile folder: which devices come back by
/// themselves, and to whom.
pub struct Note {
    path: PathBuf,
    switch_path: PathBuf,
    lock: Mutex<()>,
}

impl Note {
    pub const FILE: &str = "session-return.json";
    pub const SWITCH_FILE: &str = "session-switch.json";

    pub fn new(directory: &std::path::Path) -> Self {
        Self {
            path: directory.join(Self::FILE),
            switch_path: directory.join(Self::SWITCH_FILE),
            lock: Mutex::default(),
        }
    }

    /// Starts an intentional "Switch user" for `initiator` (empty for the local web console):
    /// clears every stale auto-return note so the previous device cannot come back onto the
    /// sign-in screen, and reserves the sign-in screen for [`SWITCH_LIFE`] (5 minutes) measured
    /// by monotonic `uptime_s` (seconds since boot).
    pub fn begin_switch_at(
        &self,
        initiator: &str,
        uptime_s: u64,
    ) -> anyhow::Result<IntentionalSwitch> {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let _ = crate::state::remove_if_there(&self.path);
        let switch = IntentionalSwitch {
            initiator: initiator.into(),
            boot_uptime_s: uptime_s,
            until_uptime_s: uptime_s.saturating_add(SWITCH_LIFE.as_secs()),
        };
        crate::state::write_json(&self.switch_path, &switch)?;
        Ok(switch)
    }

    /// Whether a switch file currently exists on disk (active or awaiting expiry cleanup).
    pub fn has_switch_file(&self) -> bool {
        self.switch_path.exists()
    }

    /// The active intentional switch at monotonic `uptime_s`, if within its 5-minute window
    /// and on the same boot.
    pub fn active_switch_at(&self, uptime_s: u64) -> Option<IntentionalSwitch> {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let sw: IntentionalSwitch = std::fs::read(&self.switch_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
        sw.is_active_at(uptime_s).then_some(sw)
    }

    /// If an intentional switch file exists and has ended at monotonic `uptime_s` (past
    /// `until_uptime_s` or after a PC restart where `uptime_s < boot_uptime_s`), removes it and
    /// returns `(switch, rebooted)` once.
    pub fn take_ended_switch_at(&self, uptime_s: u64) -> Option<(IntentionalSwitch, bool)> {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let sw: IntentionalSwitch = std::fs::read(&self.switch_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
        if sw.is_active_at(uptime_s) {
            return None;
        }
        let _ = crate::state::remove_if_there(&self.switch_path);
        let rebooted = sw.rebooted_at(uptime_s);
        Some((sw, rebooted))
    }

    /// Clears any intentional switch note (called once a user signs in or on disconnect failure).
    pub fn clear_switch(&self) {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let _ = crate::state::remove_if_there(&self.switch_path);
    }

    fn entries(&self, now: u64) -> Vec<Entry> {
        let entries: Vec<Entry> = std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        entries
            .into_iter()
            .filter(|entry| now.abs_diff(entry.at) <= NOTE_LIFE.as_secs())
            .collect()
    }

    /// `device` comes back by itself, for `account`.
    pub fn leave(&self, device: &str, account: Option<&str>) -> anyhow::Result<()> {
        self.leave_at(device, account, unix_now())
    }

    fn leave_at(&self, device: &str, account: Option<&str>, now: u64) -> anyhow::Result<()> {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut entries = self.entries(now);
        entries.retain(|entry| entry.device != device);
        entries.push(Entry {
            device: device.into(),
            account: account.map(Into::into),
            at: now,
        });
        crate::state::write_json(&self.path, &entries)
    }

    /// Whether `device` comes back by itself. It stays bound for [`NOTE_LIFE`], since one return
    /// can take a client several tries.
    pub fn returned(&self, device: &str) -> Option<Returned> {
        self.returned_at(device, unix_now())
    }

    fn returned_at(&self, device: &str, now: u64) -> Option<Returned> {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.entries(now)
            .into_iter()
            .find(|entry| entry.device == device)
            .map(|entry| Returned(entry.account))
    }

    /// The device's return is over: its next launch is one somebody pressed.
    pub fn clear(&self, device: &str) {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut entries = self.entries(unix_now());
        entries.retain(|entry| entry.device != device);
        let cleared = if entries.is_empty() {
            crate::state::remove_if_there(&self.path).map_err(Into::into)
        } else {
            crate::state::write_json(&self.path, &entries)
        };
        if let Err(error) = cleared {
            tracing::warn!(%error, "the note about a returning device could not be cleared");
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(sid: &str) -> Owner {
        Owner::Account(sid.into())
    }
    const JUST_NOW: Option<Duration> = Some(Duration::from_secs(3));

    #[test]
    fn a_device_in_use_comes_back_to_its_own_account_or_to_the_sign_in_screen() {
        let ann = Some("S-1-5-21-1");
        assert!(comes_back(ann, &account("S-1-5-21-1"), JUST_NOW));
        assert!(comes_back(ann, &Owner::Nobody, JUST_NOW));
        assert!(comes_back(ann, &Owner::Windows, JUST_NOW), "a PIN reset");
        assert!(comes_back(ann, &Owner::Unknown, JUST_NOW), "asked again");
        assert!(!comes_back(ann, &account("S-1-5-21-2"), JUST_NOW));
        // Nobody was signed in before: whoever signs in is somebody else.
        assert!(comes_back(None, &Owner::Nobody, JUST_NOW));
        assert!(!comes_back(None, &account("S-1-5-21-1"), JUST_NOW));
    }

    #[test]
    fn a_device_nobody_uses_stays_away() {
        let ann = Some("S-1-5-21-1");
        assert!(comes_back(ann, &Owner::Nobody, Some(IN_USE)));
        for last_input in [None, Some(Duration::from_secs(180))] {
            assert!(!comes_back(ann, &Owner::Nobody, last_input));
            assert!(!comes_back(ann, &account("S-1-5-21-1"), last_input));
        }
    }

    #[test]
    fn only_a_local_account_windows_made_for_itself_counts_as_nobody() {
        let of = |name, local| Owner::signed_in("S-1-5-21-9".into(), name, local);
        for name in [
            "defaultuser0",
            "DefaultUser1",
            "defaultuser100000",
            "WsiAccount",
        ] {
            assert_eq!(of(name, true), Owner::Windows, "{name}");
            assert_eq!(of(name, false), account("S-1-5-21-9"), "{name} of a domain");
        }
        for name in ["", "ann", "defaultuser", "defaultuser1x", "WsiAccount2"] {
            assert_eq!(of(name, true), account("S-1-5-21-9"), "{name}");
        }
    }

    #[test]
    fn a_note_binds_its_own_device_for_two_minutes_and_through_several_tries() {
        let directory = tempfile::tempdir().unwrap();
        let note = Note::new(directory.path());
        assert_eq!(note.returned_at("tv", 1000), None, "no note");
        note.leave_at("tv", Some("S-1-5-21-1"), 1000).unwrap();
        note.leave_at("phone", None, 1010).unwrap();

        let next = Note::new(directory.path());
        let ann = Some(Returned(Some("S-1-5-21-1".into())));
        assert_eq!(next.returned_at("tv", 1005), ann);
        assert_eq!(next.returned_at("tv", 1120), ann, "a second try");
        assert_eq!(next.returned_at("phone", 1120), Some(Returned(None)));
        assert_eq!(next.returned_at("tablet", 1005), None, "another device");
        assert_eq!(next.returned_at("tv", 1121), None, "too old");
    }

    #[test]
    fn an_intentional_switch_clears_stale_returns_reserves_initiator_and_expires_after_five_minutes()
     {
        let directory = tempfile::tempdir().unwrap();
        let note = Note::new(directory.path());
        note.leave_at("old-device", Some("S-1-5-21-1"), 1000)
            .unwrap();
        assert!(note.returned_at("old-device", 1001).is_some());

        let sw = note.begin_switch_at("tv", 1010).unwrap();
        assert_eq!(sw.initiator, "tv");
        assert_eq!(sw.until_uptime_s, 1010 + SWITCH_LIFE.as_secs());
        assert_eq!(
            note.returned_at("old-device", 1011),
            None,
            "previous device's return note must be cleared"
        );
        assert!(sw.allows_device("tv"));
        assert!(!sw.allows_device("old-device"));
        // A switch started from the PC's console (empty initiator) allows NO remote device.
        let console_sw = IntentionalSwitch {
            initiator: String::new(),
            boot_uptime_s: 1010,
            until_uptime_s: 1310,
        };
        assert!(!console_sw.allows_device("tv"));
        assert!(!console_sw.allows_device(""));
        assert_eq!(note.active_switch_at(1010), Some(sw.clone()));
        assert_eq!(note.active_switch_at(1309), Some(sw.clone()));
        assert_eq!(note.take_ended_switch_at(1309), None);

        // A PC restart (uptime resets below boot_uptime_s) ends the switch immediately.
        assert_eq!(note.active_switch_at(15), None);
        assert_eq!(note.take_ended_switch_at(15), Some((sw.clone(), true)));
        assert!(!note.has_switch_file());

        // At 5 minutes (1310), the switch expires and is taken once with rebooted = false.
        let sw = note.begin_switch_at("tv", 1010).unwrap();
        assert_eq!(note.active_switch_at(1310), None);
        assert_eq!(note.take_ended_switch_at(1310), Some((sw, false)));
        assert_eq!(note.take_ended_switch_at(1311), None);
        assert!(!note.has_switch_file());
    }

    #[test]
    fn a_return_that_is_over_leaves_the_next_launch_free() {
        let directory = tempfile::tempdir().unwrap();
        let note = Note::new(directory.path());
        note.leave("tv", Some("S-1-5-21-1")).unwrap();
        note.leave("phone", None).unwrap();
        note.clear("tv");
        assert_eq!(note.returned("tv"), None);
        assert_eq!(note.returned("phone"), Some(Returned(None)));
        note.clear("phone");
        assert!(!directory.path().join(Note::FILE).exists());
        note.clear("phone");
    }

    #[test]
    fn a_returned_stream_ends_only_for_somebody_else() {
        let ann = Returned(Some("S-1-5-21-1".into()));
        for owner in [Owner::Nobody, Owner::Windows, Owner::Unknown] {
            assert!(!ann.ends_for(&owner) && !Returned(None).ends_for(&owner));
        }
        assert!(!ann.ends_for(&account("S-1-5-21-1")));
        assert!(ann.ends_for(&account("S-1-5-21-2")));
        assert!(Returned(None).ends_for(&account("S-1-5-21-1")));
        assert_eq!(
            account("S-1-5-21-1").kind(Some("S-1-5-21-1")),
            "the same account"
        );
        assert_eq!(account("S-1-5-21-1").kind(None), "another account");
    }
}
