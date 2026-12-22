//! Whether a stream may act on the PC itself: its clipboard, its files on the clipboard, its
//! monitors, its running game's settings.
//!
//! A co-op player, a background stream and a game in a Windows session of its own share the PC
//! with whoever sits at it. Every route and control message that would reach that person's desktop
//! asks here, so that a new kind of stream is refused everywhere at once.
use std::sync::{Arc, PoisonError};

use butterpollo_config::config::Config;
use butterpollo_session::{background, session::Role, state::device_uuid};

use crate::state::{Launch, Session, Shared};

/// Whether the stream of `launch`, with the effective `config`, leaves the PC to the person
/// sitting at it. Both are needed: a co-op player and a game in its own Windows session carry the
/// mark on the launch, an ordinary background stream in its settings.
pub fn leaves_pc_alone(launch: &Launch, config: &Config) -> bool {
    launch.runs_apart() || background::enabled(config)
}

/// Whether `launch` may act on the PC's desktop. Not while its settings can't be read.
pub fn may_reach_pc(h: &Shared, launch: &Launch) -> bool {
    crate::stream::effective_config(h, launch).is_ok_and(|config| !leaves_pc_alone(launch, &config))
}

/// The live streams of `device`, a Stream before a monitor and that before an input session. For
/// what a device may do to its own stream; what reaches the PC asks [`at_the_pc`].
pub fn own_streams(h: &Shared, device: &str) -> Vec<Arc<Session>> {
    let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
    let mut own: Vec<_> = sessions
        .active
        .values()
        .filter(|s| !s.stopping() && s.launch.client.uuid == device)
        .cloned()
        .collect();
    own.sort_by_key(|s| match s.launch.role {
        Role::Stream => 0u8,
        Role::RemoteMonitor => 1,
        Role::InputOnly => 2,
    });
    own
}

/// Why a device may not act on the PC now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It streams nothing.
    NoStream,
    /// One of its streams leaves the PC alone.
    Apart,
}

/// The live streams of `device` when it may act on the PC through them: it has one, and neither
/// they nor those of its other screen leave the PC to the person sitting at it.
pub fn at_the_pc(h: &Shared, device: &str) -> Result<Vec<Arc<Session>>, Refused> {
    let own = own_streams(h, device);
    if own.is_empty() {
        return Err(Refused::NoStream);
    }
    // A second screen asks under a name of its own.
    let screens: Vec<_> = {
        let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let same = |s: &&Arc<Session>| {
            !s.stopping() && device_uuid(&s.launch.client.uuid) == device_uuid(device)
        };
        sessions.active.values().filter(same).cloned().collect()
    };
    if screens.iter().any(|s| !may_reach_pc(h, &s.launch)) {
        return Err(Refused::Apart);
    }
    Ok(own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::state::Client;

    fn start(f: &Fixture, device: &Client, id: &str, role: Role, change: impl FnOnce(&mut Launch)) {
        let mut launch = f.launch(device.clone(), role);
        launch.id = id.into();
        change(&mut launch);
        let session = Session::new(launch, Default::default());
        let mut sessions = f.host.sessions.lock().unwrap();
        sessions.active.insert(id.into(), session);
    }

    #[test]
    fn every_kind_of_stream_beside_the_pc_is_refused() {
        type Mark = fn(&mut Launch);
        let kinds: [(&str, Mark); 3] = [
            ("background", |l| l.background = Some(true)),
            ("co-op", |l| {
                l.nucleus = Some(butterpollo_session::session::Seat {
                    session: 1,
                    slot: 0,
                })
            }),
            ("a Windows session of its own", |l| l.isolated = true),
        ];
        for (name, change) in kinds {
            let f = Fixture::new();
            let device = f.client(u32::MAX);
            let refused = || at_the_pc(&f.host, &device.uuid).err();
            assert_eq!(refused(), Some(Refused::NoStream));
            start(&f, &device, "own", Role::Stream, |_| {});
            assert_eq!(refused(), None);
            // Its ordinary stream does not open the PC to the other one.
            start(&f, &device, "beside", Role::Stream, change);
            assert_eq!(refused(), Some(Refused::Apart), "{name}");
        }
    }

    #[test]
    fn neither_screen_of_a_device_reaches_the_pc_beside_an_apart_stream() {
        let f = Fixture::new();
        let device = f.client(u32::MAX);
        let mut second = device.clone();
        second.uuid = butterpollo_session::state::second_screen_uuid(&device.uuid);
        start(&f, &device, "main", Role::Stream, |l| l.isolated = true);
        start(&f, &second, "second", Role::Stream, |_| {});
        for uuid in [&device.uuid, &second.uuid] {
            assert_eq!(at_the_pc(&f.host, uuid).err(), Some(Refused::Apart));
        }
        // Another device's stream is no reason to refuse this one.
        let mut other = device.clone();
        other.uuid = "another device".into();
        start(&f, &other, "other", Role::Stream, |_| {});
        assert!(at_the_pc(&f.host, &other.uuid).is_ok());
    }

    #[test]
    fn a_stream_comes_before_a_monitor_and_an_input_session() {
        let f = Fixture::new();
        let device = f.client(u32::MAX);
        for (id, role) in [
            ("input", Role::InputOnly),
            ("monitor", Role::RemoteMonitor),
            ("stream", Role::Stream),
        ] {
            start(&f, &device, id, role, |_| {});
        }
        let own = own_streams(&f.host, &device.uuid);
        let ids: Vec<_> = own.iter().map(|s| s.launch.id.as_str()).collect();
        assert_eq!(ids, ["stream", "monitor", "input"]);
        assert!(own_streams(&f.host, "another device").is_empty());
    }
}
