//! The user-facing warnings a session raises.
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Warning {
    pub code: String,
    pub message: String,
}

/// How long a dropped packet, frame or input stays on the stream card after
/// it last happened.
pub const EVENT_PERIOD: Duration = Duration::from_secs(30);

/// Current warnings by condition code, each with an optional expiry.
type WarningEntries = BTreeMap<String, (String, Option<Instant>)>;

#[derive(Default)]
pub struct Warnings {
    entries: std::sync::Mutex<WarningEntries>,
    /// A bit per present code's hash: clearing an absent code, as per-frame
    /// recovery paths do on a healthy stream, takes no lock.
    pub(super) present: AtomicU64,
    /// What the console's stream details say beside the figures, by code: nothing is wrong.
    notes: std::sync::Mutex<BTreeMap<String, String>>,
}
pub(super) fn warning_bit(code: &str) -> u64 {
    let hash = code.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    1 << (hash % 64)
}
fn warning_bits(entries: &WarningEntries) -> u64 {
    entries
        .keys()
        .fold(0, |bits, code| bits | warning_bit(code))
}
impl Warnings {
    /// Keep one current warning per condition, without flooding a retry loop.
    pub fn set(&self, code: &str, message: impl AsRef<str>) {
        self.insert(code, message.as_ref(), None);
    }
    /// A recurring event rather than a lasting condition: shown until
    /// `period` passes without it, and logged again only after that.
    pub fn event(&self, code: &str, message: impl AsRef<str>, period: Duration) {
        self.insert(code, message.as_ref(), Some(Instant::now() + period));
    }
    fn insert(&self, code: &str, message: &str, expires: Option<Instant>) {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap();
        match entries.get_mut(code) {
            Some((current, until)) if current == message && until.is_none_or(|at| at > now) => {
                *until = expires;
            }
            _ => {
                tracing::warn!(code, "{message}");
                entries.insert(code.into(), (message.into(), expires));
                self.present.fetch_or(warning_bit(code), Ordering::Release);
            }
        }
    }
    pub fn clear(&self, code: &str) {
        if self.present.load(Ordering::Acquire) & warning_bit(code) == 0 {
            return;
        }
        let mut entries = self.entries.lock().unwrap();
        if entries.remove(code).is_some() {
            self.present
                .store(warning_bits(&entries), Ordering::Release);
        }
    }
    /// Says `message` in the stream's details, or takes it back.
    pub fn note(&self, code: &str, message: Option<String>) {
        let mut notes = self.notes.lock().unwrap();
        match message {
            Some(message) => notes.insert(code.into(), message),
            None => notes.remove(code),
        };
    }
    pub fn notes(&self) -> Vec<Warning> {
        let notes = self.notes.lock().unwrap();
        notes
            .iter()
            .map(|(code, message)| Warning {
                code: code.clone(),
                message: message.clone(),
            })
            .collect()
    }
    pub fn snapshot(&self) -> Vec<Warning> {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|_, (_, until)| until.is_none_or(|at| at > now));
        if entries.len() != before {
            self.present
                .store(warning_bits(&entries), Ordering::Release);
        }
        entries
            .iter()
            .map(|(code, (message, _))| Warning {
                code: code.clone(),
                message: message.clone(),
            })
            .collect()
    }
}

impl butterpollo_media_policy::WarningSink for Warnings {
    fn set(&self, code: &str, message: &str) {
        Warnings::set(self, code, message);
    }

    fn event(&self, code: &str, message: &str, period: Duration) {
        Warnings::event(self, code, message, period);
    }

    fn clear(&self, code: &str) {
        Warnings::clear(self, code);
    }

    fn replay(&self, target: &dyn butterpollo_media_policy::WarningSink) {
        let now = Instant::now();
        let entries: Vec<_> = {
            let entries = self.entries.lock().unwrap();
            entries
                .iter()
                .map(|(code, (message, until))| (code.clone(), message.clone(), *until))
                .collect()
        };
        for (code, message, until) in entries {
            match until {
                Some(until) if until > now => target.event(&code, &message, until - now),
                Some(_) => {}
                None => target.set(&code, &message),
            }
        }
    }

    fn snapshot(&self) -> Vec<butterpollo_media_policy::RecordedWarning> {
        self.snapshot()
            .into_iter()
            .map(|warning| butterpollo_media_policy::RecordedWarning {
                code: warning.code,
                message: warning.message,
            })
            .collect()
    }
}
