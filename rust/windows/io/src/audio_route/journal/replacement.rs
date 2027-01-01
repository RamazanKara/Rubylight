//! A last resort for speakers that stayed inactive. Only active hardware
//! outputs qualify, and only while our speakers are still the default.

use super::{Endpoint, Journal, RestoreBackend, controller_speaker, host_owned, present};
use crate::audio_route::{controller, policy};
use anyhow::Result;
use butterpollo_media_policy::audio_defaults::Defaults;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};
use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::PCWSTR,
};

// Longer than the watcher's whole HDMI settle schedule. Count from the
// failed restore, never from the start of a possibly hours-long stream.
const GRACE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::audio_route) struct Speaker {
    id: String,
    container: Option<String>,
    adapter: String,
    description: String,
}

impl Speaker {
    fn of(endpoint: &Endpoint) -> Self {
        Self {
            id: endpoint.id.clone(),
            container: controller::container(&endpoint.id),
            adapter: endpoint.adapter.clone(),
            description: endpoint.description.clone(),
        }
    }

    fn similarity(&self, other: &Self) -> u8 {
        let same_kind = !self.description.is_empty()
            && self.description.eq_ignore_ascii_case(&other.description);
        if self.container.is_some() && self.container == other.container {
            return 2 + u8::from(same_kind);
        }
        // Windows sometimes adds "2- " after a USB port change.
        let product = |name: &str| {
            name.trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start_matches(['-', ' '])
                .to_ascii_lowercase()
        };
        u8::from(
            same_kind
                && !self.adapter.is_empty()
                && product(&self.adapter) == product(&other.adapter),
        )
    }
}

pub(in crate::audio_route) fn remember(
    before: &Defaults,
    all: &[Endpoint],
    previous: &[Speaker],
) -> Vec<Speaker> {
    let mut speakers: Vec<Speaker> = Vec::new();
    for id in before.iter().flatten() {
        let matches = |s: &Speaker| s.id.eq_ignore_ascii_case(id);
        if speakers.iter().any(matches) {
            continue;
        }
        if let Some(speaker) = previous.iter().find(|s| matches(s)).cloned().or_else(|| {
            all.iter()
                .find(|e| e.id.eq_ignore_ascii_case(id))
                .map(Speaker::of)
        }) {
            speakers.push(speaker);
        }
    }
    speakers
}

// Windows stores the role level and the last selection as a SYSTEMTIME.
// Sort by date and time, excluding the day of the week.
type Preference = (u32, [u16; 7]);

fn preference(id: &str, role: usize) -> Preference {
    let Some((_, guid)) = id.rsplit_once('.') else {
        return Default::default();
    };
    let key = crate::text::to_wide(&format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{guid}"
    ));
    let read = |name: &str, flags, bytes: &mut [u8]| {
        let name = crate::text::to_wide(&format!("{name}:{role}"));
        let mut size = bytes.len() as u32;
        // SAFETY: strings and output slice live through the call; size bounds the write.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                flags,
                None,
                Some(bytes.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status != ERROR_SUCCESS || size as usize != bytes.len() {
            bytes.fill(0);
        }
    };
    let mut level = [0; 4];
    let mut when = [0; 16];
    read("Level", RRF_RT_REG_DWORD, &mut level);
    read("Role", RRF_RT_REG_BINARY, &mut when);
    (
        u32::from_le_bytes(level),
        [0, 2, 6, 8, 10, 12, 14].map(|i| u16::from_le_bytes([when[i], when[i + 1]])),
    )
}

#[derive(Clone, Default)]
pub(in crate::audio_route) struct Outputs {
    physical: Vec<(Speaker, [Preference; 3])>,
}

impl Outputs {
    pub(super) fn windows() -> Result<Self> {
        Ok(Self::from_active(
            &policy::endpoints()?,
            controller::physical,
            preference,
        ))
    }

    pub(in crate::audio_route) fn from_active(
        active: &[Endpoint],
        hardware: impl Fn(&str) -> bool,
        preference: impl Fn(&str, usize) -> Preference,
    ) -> Self {
        let physical = active
            .iter()
            .filter(|e| {
                !e.virtual_sink
                    && !host_owned(active, &e.id)
                    && !controller_speaker(active, &e.id)
                    && hardware(&e.id)
            })
            .map(|e| {
                (
                    Speaker::of(e),
                    std::array::from_fn(|i| preference(&e.id, i)),
                )
            })
            .collect();
        Self { physical }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::audio_route) struct Replacement {
    pub speakers: Vec<Speaker>,
    // A repaired role can have no saved ID at all. Never enroll it again
    // while a different role or format is waiting.
    pub finished: [bool; 3],
    pub missing_since: [Option<SystemTime>; 3],
    /// No usable baseline survived (damaged journal or a one-time migration).
    pub repair: bool,
    pub migration: bool,
}

impl Replacement {
    /// A launch can interrupt the wait for hardware. Its snapshot filters
    /// Steam IDs out, so keep the reason why a missing target needs repair.
    pub(in crate::audio_route) fn for_stream(
        pending: Option<&Journal>,
        host_audio: bool,
        before: &Defaults,
        speakers: Vec<Speaker>,
        all: &[Endpoint],
    ) -> Self {
        let finished = std::array::from_fn(|i| {
            before[i].is_none() && pending.is_some_and(|j| j.replacement.finished[i])
        });
        // An applied host playback sink is the player's own choice.
        let repair = !host_audio
            && pending.is_some_and(|j| j.replacement.repair || j.only_host_defaults(all))
            && (0..3).any(|i| !finished[i] && before[i].is_none());
        Self {
            speakers,
            finished,
            repair,
            ..Default::default()
        }
    }

    /// Only a successful enumeration can put the watcher to sleep until
    /// another device arrives. Errors and the grace interval need a retry.
    pub(super) fn choose(
        &mut self,
        current: &Defaults,
        targets: &mut Defaults,
        all: &[Endpoint],
        backend: &dyn RestoreBackend,
        host_only: bool,
        applied: &str,
    ) -> Result<()> {
        if (self.repair || host_only) && (all.is_empty() || current.iter().all(Option::is_none)) {
            anyhow::bail!("audio defaults still unavailable");
        }
        let mut outputs = None;
        let mut waiting = false;
        for (i, target) in targets.iter_mut().enumerate() {
            if self.finished[i] {
                *target = None;
                continue;
            }
            let on_our_speakers = current[i].as_deref().map_or(target.is_some(), |id| {
                if self.migration {
                    all.iter()
                        .any(|e| e.virtual_sink && e.id.eq_ignore_ascii_case(id))
                } else {
                    host_owned(all, id)
                        || (self.repair && target.is_none() && id.eq_ignore_ascii_case(applied))
                }
            });
            if !on_our_speakers
                || target
                    .as_deref()
                    .map_or(!self.repair && !host_only, |id| present(all, id))
            {
                self.missing_since[i] = None;
                continue;
            }
            let now = SystemTime::now();
            let since = self.missing_since[i].get_or_insert(now);
            *since = (*since).min(now);
            let old = target.as_deref();
            let choice = (|| {
                if !self.migration && now.duration_since(*since).unwrap_or_default() < GRACE {
                    return None;
                }
                let outputs = outputs
                    .get_or_insert_with(|| backend.outputs().ok())
                    .as_ref()?;
                let saved = self
                    .speakers
                    .iter()
                    .find(|s| old.is_some_and(|id| s.id.eq_ignore_ascii_case(id)));
                outputs
                    .physical
                    .iter()
                    .max_by_key(|(speaker, levels)| {
                        (saved.map_or(0, |s| s.similarity(speaker)), levels[i])
                    })
                    .map(|(s, _)| s.id.clone())
            })();
            if let Some(id) = choice {
                *target = Some(id);
            } else {
                waiting = true;
            }
        }
        if waiting {
            if matches!(outputs, Some(Some(ref inventory)) if inventory.physical.is_empty()) {
                anyhow::bail!(NoOutput);
            }
            anyhow::bail!("audio default still waiting for its device to return");
        }
        Ok(())
    }
}

/// No active hardware exists. A timer cannot make an output appear.
#[derive(Debug)]
pub(in crate::audio_route) struct NoOutput;

impl std::fmt::Display for NoOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("waiting for a playback device to connect")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_container_prefers_the_same_headset_function() {
        let game = Speaker {
            container: Some("headset".into()),
            description: "Headphones".into(),
            ..Default::default()
        };
        let chat = Speaker {
            description: "Headset Earphone".into(),
            ..game.clone()
        };
        assert_eq!(game.similarity(&game), 3);
        assert_eq!(game.similarity(&chat), 2);
        assert!(chat.similarity(&chat) > chat.similarity(&game));
    }
}
