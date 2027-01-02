//! Who a device is and what it may do, whatever protocol it speaks: its pairing by certificate, its
//! second screen, its permissions, and ending or releasing what it holds.

use crate::{state::Shared, tls::Connection};
use anyhow::{Context, Result, bail};
use butterpollo_session::{
    session::Role,
    state::{Client, device_uuid},
};

/// This device has no pairing record (or presents another device's certificate).
pub const CLIENT_NOT_PAIRED: &str =
    "This PC does not know this device. Pair it again, then start the stream.";
/// This device's pairing record exists but the PC has it switched off.
pub const CLIENT_DISABLED: &str = "This device is switched off on the PC. In the Rubylight console, under Devices, turn on Allow this device to connect.";
/// This device is paired and enabled but lacks the permission this launch needs.
pub const CLIENT_NOT_PERMITTED: &str =
    "Turn on Launch apps for this device in the Rubylight console, under Devices.";
/// Only for the proven holder of a timed device certificate.
pub const CLIENT_ACCESS_ENDED: &str = rubylight_protocol::access::ENDED_REASON;

/// Re-pairing the same certificate cannot lift an owner restriction.
pub fn pairing_refusal(
    state: &butterpollo_session::state::PairedState,
    der: &[u8],
) -> Option<&'static str> {
    if state.client_by_certificate(der).is_some() {
        return None;
    }
    let known = state.refused_by_certificate(der)?;
    if known.access_ended() {
        Some(CLIENT_ACCESS_ENDED)
    } else {
        (!known.enabled).then_some(CLIENT_DISABLED)
    }
}
pub fn authenticated(h: &Shared, connection: &Connection, permission: u32) -> Result<Client> {
    check(h, connection, permission, true)
}

/// Reading status on behalf of a subscription is not an incoming device request.
/// Check the same grant without extending the grace period after a wake.
pub fn status_client(h: &Shared, connection: &Connection) -> Result<Client> {
    check(h, connection, 0, false)
}

fn check(h: &Shared, connection: &Connection, permission: u32, activity: bool) -> Result<Client> {
    if !connection.tls {
        bail!("TLS client authentication required");
    }
    let der = connection
        .certificate
        .as_deref()
        .context("client certificate required")?;
    let state = h.paired.read().unwrap();
    let Some(c) = state.client_by_certificate(der) else {
        bail!(match state.refused_by_certificate(der) {
            Some(known) if known.access_ended() => CLIENT_ACCESS_ENDED,
            Some(known) if !known.enabled => CLIENT_DISABLED,
            Some(_) => CLIENT_NOT_PERMITTED,
            None => CLIENT_NOT_PAIRED,
        });
    };
    // An invited device's time ends here, not at the sweep that unpairs it later.
    if crate::invites::invited_expired(c) {
        bail!(CLIENT_NOT_PAIRED);
    }
    if !c.allows(permission) {
        let permission = match permission {
            0x0100_0000 => "List apps",
            0x0200_0000 => "View streams",
            0x0400_0000 => "Launch apps",
            _ => "this permission",
        };
        bail!("Turn on {permission} for this device in the Rubylight console, under Devices.");
    }
    if activity {
        crate::wake::note_client_request(h);
    }
    Ok(as_requested(c.clone(), connection))
}
/// The paired device as this request's sender: its second screen when the request says so
/// ([`Connection::second_screen`]), so a request about a stream reaches that screen's stream.
/// The device's own pairing, permissions and settings are the same either way.
pub fn as_requested(client: Client, connection: &Connection) -> Client {
    if connection.second_screen {
        client.second_screen()
    } else {
        client
    }
}
/// Whether `c` comes from a paired, enabled device, as [`authenticated`]
/// finds it, without noting a request.
pub fn paired_connection(h: &Shared, c: &Connection) -> bool {
    c.tls
        && c.certificate.as_deref().is_some_and(|der| {
            h.paired
                .read()
                .unwrap()
                .client_by_certificate(der)
                .is_some()
        })
}
/// Watching a stream needs the view or the launch permission, as in
/// Vibepollo: a device that may launch a game may also resume it.
pub const VIEW: u32 = (1 << 25) | (1 << 26);
pub fn authenticated_viewer(h: &Shared, connection: &Connection) -> Result<Client> {
    let client = authenticated(h, connection, 0)?;
    if client.perm & VIEW == 0 {
        bail!(
            "Turn on View streams or Launch apps for this device in the Rubylight console, under Devices."
        );
    }
    Ok(client)
}
/// Whether two clients are one device's screens: a quit closes the game of both.
pub fn same_device(a: &str, b: &str) -> bool {
    butterpollo_session::state::device_uuid(a) == butterpollo_session::state::device_uuid(b)
}
pub fn remote_owner(h: &Shared, client: &str) -> butterpollo_session::remote::Owner {
    use butterpollo_session::remote::Owner;
    if h.monitors.lock().unwrap().contains_key(client) {
        return Owner::Monitor;
    }
    let sessions = h.sessions.lock().unwrap();
    if sessions
        .pending
        .values()
        .any(|s| s.client.uuid == client && s.role == Role::RemoteMonitor)
        || sessions.active.values().any(|s| {
            !s.stopping() && s.launch.client.uuid == client && s.launch.role == Role::RemoteMonitor
        })
    {
        Owner::Monitor
    } else if sessions
        .pending
        .values()
        // A sound-only session holds no remote input: the device's game stays its own.
        .any(|s| s.client.uuid == client && s.role == Role::InputOnly && !s.sound_only())
        || sessions.active.values().any(|s| {
            !s.stopping()
                && s.launch.client.uuid == client
                && s.launch.role == Role::InputOnly
                && !s.launch.sound_only()
        })
    {
        Owner::Input
    } else {
        Owner::None
    }
}
/// Keeps what the device's client calls itself, for the console's warning
/// about known-broken client builds. A request without one clears it.
pub fn note_client_agent(h: &Shared, uuid: &str, agent: Option<&str>) {
    let agent = agent
        .map(|v| v.trim().chars().take(256).collect::<String>())
        .unwrap_or_default();
    let mut agents = h.client_agents.lock().unwrap();
    if agent.is_empty() {
        agents.remove(uuid);
    } else {
        agents.insert(uuid.to_owned(), agent);
    }
}
/// Whether `client` has a stream of the running game to come back to, though another device or
/// nobody owns the game: `/resume` takes it up again. Nightjar asks this after a lost connection and
/// when the player returns, and a game that isn't named means that the PC ended the stream. Any
/// other device learns nothing of the game.
pub fn comes_back(h: &Shared, client: &Client, generation: &str) -> bool {
    if client.perm & VIEW == 0 || crate::invites::invited(client).is_some() {
        return false;
    }
    h.device_guests
        .place_in(generation, &client.uuid)
        .unwrap_or_else(|| {
            h.current_app.lock().unwrap().as_ref().is_some_and(|game| {
                game.generation == generation
                    && game.streamed_by.contains(device_uuid(&client.uuid))
            })
        })
}
/// Ends every session of a paired device, its second screen's too: an unpaired or turned off
/// device keeps neither streaming.
pub fn end_device(h: &Shared, device: &str) {
    h.stop_launch(|launching| same_device(launching, device));
    let device = butterpollo_session::state::device_uuid(device);
    for uuid in [
        device.to_owned(),
        butterpollo_session::state::second_screen_uuid(device),
    ] {
        let canceled = h.sessions.lock().unwrap().request_stop(Some(&uuid));
        drop(canceled);
        crate::remote_display::disconnect(h, Some(&uuid));
    }
}
/// Ends every session and in-flight launch of all paired devices (called on unpair-all).
pub fn end_all_devices(h: &Shared) {
    h.stop_launch(|_| true);
    let canceled = h.sessions.lock().unwrap().request_stop(None);
    drop(canceled);
    crate::remote_display::disconnect(h, None);
}
/// Releases what an unpaired or turned off device held — guest places, parked controllers,
/// Radeon settings, game files, and Internet Play rendezvous entries — for both of its screens.
pub fn release_device(h: &Shared, device: &str) {
    let device = butterpollo_session::state::device_uuid(device);
    h.device_guests.remove_device(h, device);
    for uuid in [
        device.to_owned(),
        butterpollo_session::state::second_screen_uuid(device),
    ] {
        h.nucleus.release_device(&uuid);
        h.usb.end_ahead(&uuid);
        h.controller_sessions.unplug_device(&uuid);
        h.radeon.release_device(&uuid);
        h.game_files.release_device(&h.directory, &uuid);
        crate::stream::clipboard_blobs::CLIPBOARD_BLOBS.release_device(&uuid);
    }
    crate::internet_play::refresh(h);
}
/// Releases guest places, co-op seats, parked controllers, Radeon settings, game files,
/// and Internet Play rendezvous entries for all devices (called on unpair-all).
pub fn release_all_devices(h: &Shared) {
    h.device_guests.remove_all(h);
    h.nucleus.release_all_devices();
    h.controller_sessions.unplug_all();
    h.radeon.release_all();
    h.game_files.release_all(&h.directory);
    crate::stream::clipboard_blobs::CLIPBOARD_BLOBS.release_all();
    crate::internet_play::refresh(h);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;

    /// Unpairing every device at once: no stream and nothing any of them held stays.
    #[test]
    fn unpairing_all_devices_ends_and_releases_each_of_them() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        let f = Fixture::new();
        let h = &f.host;
        let mut streams = Vec::new();
        let devices = ["first of all", "second of all", "second of all#screen2"];
        for uuid in devices {
            let mut client = f.client(u32::MAX);
            client.uuid = uuid.into();
            streams.push(f.session(client, Role::Stream));
            store.insert_blob(uuid, "image/png", vec![1], 10).unwrap();
        }
        // Streams end first; what is held goes with the second step.
        end_all_devices(h);
        assert!(streams.iter().all(|stream| stream.stopping()));
        assert!(devices.iter().all(|uuid| store.blob_count(uuid) == 1));
        release_all_devices(h);
        assert!(devices.iter().all(|uuid| store.blob_count(uuid) == 0));
    }
}
