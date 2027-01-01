//! A last resort for speakers Windows no longer knows. Only active hardware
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
        Media::Audio::{DEVICE_STATE, DEVICE_STATEMASK_ALL, eRender},
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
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
        if self.container.is_some() && self.container == other.container {
            return 2;
        }
        // Windows sometimes adds "2- " after a USB port change.
        let product = |name: &str| {
            name.trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start_matches(['-', ' '])
                .to_ascii_lowercase()
        };
        u8::from(
            !self.description.is_empty()
                && !self.adapter.is_empty()
                && self.description.eq_ignore_ascii_case(&other.description)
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

// Per-role Windows endpoint preference. Some drivers have no recorded
// user preference, so keep the Windows default as the tie-breaker.
fn level(id: &str, role: usize) -> u32 {
    let Some((_, guid)) = id.rsplit_once('.') else {
        return 0;
    };
    let key = crate::text::to_wide(&format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{guid}"
    ));
    let name = crate::text::to_wide(&format!("Level:{role}"));
    let mut value = 0u32;
    let mut size = 4;
    // SAFETY: strings live through the call and the DWORD fits in value.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS { value } else { 0 }
}

#[derive(Clone, Default)]
pub(in crate::audio_route) struct Outputs {
    pub registered: Vec<Endpoint>,
    pub physical: Vec<(Speaker, [u32; 3], bool)>,
}

impl Outputs {
    pub(super) fn windows() -> Result<Self> {
        let registered = policy::endpoints_for_state(eRender, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let active = policy::endpoints()?;
        Ok(Self::from_active(
            registered,
            &active,
            controller::physical,
            level,
        ))
    }

    pub(in crate::audio_route) fn from_active(
        registered: Vec<Endpoint>,
        active: &[Endpoint],
        hardware: impl Fn(&str) -> bool,
        level: impl Fn(&str, usize) -> u32,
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
                    std::array::from_fn(|i| level(&e.id, i)),
                    e.default,
                )
            })
            .collect();
        Self {
            registered,
            physical,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::audio_route) struct Replacement {
    pub speakers: Vec<Speaker>,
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
        speakers: Vec<Speaker>,
        all: &[Endpoint],
    ) -> Self {
        let repair = pending.is_some_and(|j| j.replacement.repair || j.only_host_defaults(all));
        Self {
            speakers,
            repair,
            migration: pending.is_some_and(|j| j.replacement.migration),
            ..Default::default()
        }
    }

    /// Returns whether any role has to wait for an output. A failed
    /// enumeration is never evidence that a specific device is gone.
    pub(super) fn choose(
        &mut self,
        current: &Defaults,
        targets: &mut Defaults,
        all: &[Endpoint],
        backend: &dyn RestoreBackend,
        host_only: bool,
    ) -> bool {
        if (self.repair || host_only) && (all.is_empty() || current.iter().all(Option::is_none)) {
            return true;
        }
        let mut outputs = None;
        let mut waiting = false;
        for (i, target) in targets.iter_mut().enumerate() {
            let on_our_speakers = current[i].as_deref().is_some_and(|id| {
                if self.migration {
                    all.iter()
                        .any(|e| e.virtual_sink && e.id.eq_ignore_ascii_case(id))
                } else {
                    host_owned(all, id)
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
            let old = target.as_deref();
            let choice = (|| {
                if !self.migration && now.duration_since(*since).unwrap_or_default() < GRACE {
                    return None;
                }
                let outputs = outputs
                    .get_or_insert_with(|| backend.outputs().ok())
                    .as_ref()?;
                // Even an endpoint Windows currently lists only as unplugged
                // or disabled can be a sleeping television or headset.
                if old.is_some_and(|id| present(&outputs.registered, id)) {
                    return None;
                }
                let saved = self
                    .speakers
                    .iter()
                    .find(|s| old.is_some_and(|id| s.id.eq_ignore_ascii_case(id)));
                outputs
                    .physical
                    .iter()
                    .max_by_key(|(speaker, levels, default)| {
                        (
                            saved.map_or(0, |s| s.similarity(speaker)),
                            levels[i],
                            *default,
                        )
                    })
                    .map(|(s, _, _)| s.id.clone())
            })();
            if let Some(id) = choice {
                *target = Some(id);
            } else {
                waiting = true;
            }
        }
        waiting
    }
}
