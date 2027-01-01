//! What the PC's own sound means for Work, and the two repairs of it. Work plays into Steam
//! Streaming Speakers, so they have to be there and nothing of the PC may play into them.
//! Nothing here runs by itself: each repair is one press, for a device the person was shown.

use super::{
    ACTIVE, PLAYBACK_SETUP,
    journal::pending,
    policy::{
        Endpoint, Policy, ROLES, defaults, device_names, disabled_endpoints, endpoints, host_owned,
    },
    snapshot::select_physical_speaker,
    steam_driver::{self, Defaults, HostDefaults},
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use std::path::Path;

/// Whether the speakers Work plays into are there, and what would bring them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualSpeakers {
    Ready,
    /// Switched off in the Windows sound settings.
    Off,
    /// Steam is here and brings their driver.
    Installable,
    NoSteam,
}

/// The PC's sound as Setup shows it. The name of the speakers is the one thing here that names a
/// device of the PC: a yes to switch has to say to which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcSound {
    /// A stream has the PC's sound now and gives it back when it ends.
    pub streaming: bool,
    /// The speakers Windows would play through again.
    pub speakers: Option<String>,
    pub virtual_speakers: VirtualSpeakers,
}

impl PcSound {
    /// Only looks.
    pub fn observe(directory: &Path) -> Self {
        let _com = crate::os_helpers::ComGuard::new();
        let available = endpoints().unwrap_or_default();
        Self {
            streaming: streaming(),
            speakers: own_speakers(directory, &available).map(|speakers| speakers.name.clone()),
            virtual_speakers: if available.iter().any(|endpoint| endpoint.virtual_sink) {
                VirtualSpeakers::Ready
            } else if steam_driver::has_disabled_virtual_sink(
                &disabled_endpoints().unwrap_or_default(),
            ) {
                VirtualSpeakers::Off
            } else if steam_driver::steam_inf().is_some() {
                VirtualSpeakers::Installable
            } else {
                VirtualSpeakers::NoSteam
            },
        }
    }
}

fn streaming() -> bool {
    ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some()
}

fn own_speakers<'a>(directory: &Path, available: &'a [Endpoint]) -> Option<&'a Endpoint> {
    let before = pending(directory).map(|journal| journal.before);
    choose(
        available,
        before.unwrap_or_default(),
        defaults().unwrap_or_default(),
    )
}

/// What the person had before a stream, else what Windows still uses for calls or anything else,
/// else the first real speakers.
fn choose(
    available: &[Endpoint],
    before: [Option<String>; 3],
    [console, multimedia, calls]: [Option<String>; 3],
) -> Option<&Endpoint> {
    let real = |id: &Option<String>| {
        id.as_deref().is_some_and(|id| {
            !host_owned(available, id) && available.iter().any(|e| e.id.eq_ignore_ascii_case(id))
        })
    };
    let wanted = if before.iter().any(real) {
        before
    } else {
        [calls, multimedia, console]
    };
    select_physical_speaker(available, &wanted)
}

/// Makes the PC's own speakers the default again wherever a virtual one is. `name` is what the
/// person said yes to; with other speakers by now nothing changes.
pub fn restore_speakers(directory: &Path, name: &str) -> Result<()> {
    let _com = crate::os_helpers::ComGuard::new()?;
    // No stream may begin or end in between: it has the defaults, and puts them back itself.
    let _setup = PLAYBACK_SETUP
        .try_lock()
        .ok()
        .context("audio routing is busy")?;
    let active = ACTIVE.try_lock().ok().context("audio routing is busy")?;
    ensure!(active.is_none(), "a stream has the PC's sound");
    let available = endpoints()?;
    let speakers = own_speakers(directory, &available)
        .filter(|speakers| speakers.name == name)
        .context("the PC's speakers changed")?;
    let before = defaults()?;
    switch(&HostDefaults(Policy::new()?), &speakers.id, |id| {
        host_owned(&available, id)
    })?;
    tracing::info!(
        before = device_names(&available, &before),
        after = device_names(&available, &defaults()?),
        "Windows plays through the PC's own speakers again"
    );
    Ok(())
}

/// Every role on a virtual device moves to `speakers`. One the person chose stays.
fn switch(audio: &dyn Defaults, speakers: &str, owned: impl Fn(&str) -> bool) -> Result<()> {
    for (current, role) in audio.defaults()?.into_iter().zip(ROLES) {
        if current.is_none_or(|id| owned(&id)) {
            audio.set_default(speakers, role)?;
        }
    }
    ensure!(
        !audio.defaults()?.iter().flatten().any(|id| owned(id)),
        "Windows kept a virtual default"
    );
    Ok(())
}

/// Brings Steam's speakers: switches them on, or installs the driver that Steam has on this PC.
/// Windows' defaults are the same afterwards.
pub fn add_virtual_speakers(config: &Config, directory: &Path) -> Result<()> {
    let _com = crate::os_helpers::ComGuard::new()?;
    steam_driver::add_steam_speakers(config, directory)?;
    ensure!(
        endpoints()?.iter().any(|endpoint| endpoint.virtual_sink),
        "Steam Streaming Speakers did not appear"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::Media::Audio::ERole;

    fn endpoint(id: &str, name: &str, adapter: &str) -> Endpoint {
        Endpoint {
            id: id.into(),
            name: name.into(),
            description: name.into(),
            adapter: adapter.into(),
            default: false,
            virtual_sink: adapter == "Steam Streaming Speakers",
        }
    }

    fn devices() -> Vec<Endpoint> {
        vec![
            endpoint(
                "steam",
                "Speakers (Steam Streaming Speakers)",
                "Steam Streaming Speakers",
            ),
            endpoint("monitor", "Monitor (Display Audio)", "Display Audio"),
            endpoint("onboard", "Speakers (Onboard Audio)", "Onboard Audio"),
        ]
    }

    fn ids(ids: [&str; 3]) -> [Option<String>; 3] {
        ids.map(|id| (!id.is_empty()).then(|| id.to_owned()))
    }

    /// RL#332: the default was Steam's, and calls still went to the speakers on the desk.
    #[test]
    fn the_speakers_offered_are_the_ones_the_person_uses() {
        let devices = devices();
        let chosen = |before, now| choose(&devices, ids(before), ids(now)).map(|e| e.id.as_str());
        let none = ["", "", ""];
        assert_eq!(chosen(none, ["steam", "steam", "onboard"]), Some("onboard"));
        assert_eq!(chosen(none, ["steam", "onboard", "steam"]), Some("onboard"));
        // A stream that broke off left behind what was there before it.
        assert_eq!(
            chosen(["onboard"; 3], ["steam", "steam", "monitor"]),
            Some("onboard")
        );
        // Those speakers are unplugged now, and nothing says which others are meant.
        assert_eq!(chosen(["gone"; 3], ["steam"; 3]), Some("monitor"));
        assert_eq!(
            choose(&devices[..1], ids(none), ids(["steam"; 3])),
            None,
            "a virtual device is never offered as the PC's own"
        );
    }

    struct Windows(RefCell<[Option<String>; 3]>, bool);
    impl Defaults for Windows {
        fn defaults(&self) -> Result<[Option<String>; 3]> {
            Ok(self.0.borrow().clone())
        }
        fn set_default(&self, id: &str, role: ERole) -> Result<()> {
            if self.1 {
                self.0.borrow_mut()[role.0 as usize] = Some(id.into());
            }
            Ok(())
        }
    }

    #[test]
    fn only_a_default_on_a_virtual_device_moves_and_a_refusal_is_no_success() {
        let devices = devices();
        let owned = |id: &str| host_owned(&devices, id);
        let windows = Windows(RefCell::new(ids(["steam", "steam", "monitor"])), true);
        switch(&windows, "onboard", owned).unwrap();
        assert_eq!(
            windows.0.into_inner(),
            ids(["onboard", "onboard", "monitor"])
        );
        let refuses = Windows(RefCell::new(ids(["steam"; 3])), false);
        assert!(switch(&refuses, "onboard", owned).is_err());
    }
}
