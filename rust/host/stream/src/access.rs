//! Enforce paired-device deadlines on streams and retire their resources.
//! Request handlers check the actual time independently of this cleanup.
use crate::state::Shared;
use butterpollo_session::state::{Client, access, device_uuid};

/// A pairing can also shorten an existing certificate's grant. Read the
/// current roster to serialize concurrent edits, in the same lock order
/// as the launch hand-off (paired state, then sessions).
pub fn changed(h: &Shared) {
    {
        let state = h.paired.read().unwrap();
        let mut sessions = h.sessions.lock().unwrap();
        let find = |uuid: &str| state.clients.iter().find(|c| c.uuid == device_uuid(uuid));
        for s in sessions.active.values() {
            if let Some(client) = find(&s.launch.client.uuid) {
                s.set_access_end(client.access_end());
            }
        }
        for launch in sessions.pending.values_mut() {
            if let Some(client) = find(&launch.client.uuid) {
                launch.client.refresh_access(client);
            }
        }
    }
    h.invites.notify_sweeper();
}

pub(crate) fn pending(h: &Shared) -> bool {
    h.paired
        .read()
        .unwrap()
        .clients
        .iter()
        .any(Client::access_pending)
}

fn retire(h: &Shared, uuid: &str) {
    // Renewal may have won since the checkpoint. Keep it serialized until
    // both screens and their resources are released, without blocking readers.
    let _cleanup = h.access_cleanup.lock().unwrap();
    if !h
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .any(|c| c.uuid == uuid && c.access_ended())
    {
        return;
    }
    crate::device_access::end_device(h, uuid);
    if let Some(live) = h.workspaces.get()
        && !live.invalidate(Some(uuid))
    {
        tracing::warn!("Work provider cleanup pending after device access ended");
    }
    crate::device_access::release_device(h, uuid);
}

pub(crate) fn sweep(h: &Shared) {
    let time = access::now();
    if !h
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .any(|c| c.access_checkpoint_due(time))
    {
        return;
    }
    let mut ended = Vec::new();
    let snapshot = {
        let mut state = h.paired.write().unwrap();
        let time = access::now();
        let mut dirty = false;
        for c in &mut state.clients {
            if c.checkpoint_access(time) {
                dirty = true;
                if !c.access_pending() {
                    ended.push(c.uuid.clone());
                }
            }
        }
        if !dirty {
            return;
        }
        if !ended.is_empty() {
            h.invites.reconcile_creators(&state.clients);
            if h.work_access.reconcile(&state.clients).is_err() {
                tracing::warn!("Could not retire Work permissions after device access ended");
            }
        }
        state.snapshot()
    };
    if !ended.is_empty() {
        h.notify_webrtc_clients_changed();
        if let Err(error) = crate::wake_relay::reconcile_paired(h, true) {
            tracing::warn!(%error, "Could not update wake relays after device access ended");
        }
    }
    for uuid in ended {
        retire(h, &uuid);
    }
    if let Err(error) = snapshot.save(&h.paired_path) {
        tracing::warn!(%error, "Could not save device access checkpoint");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    #[test]
    fn access_ends_stale_cleanup_leaves_a_renewed_stream_alone() {
        let f = Fixture::new();
        let mut client = f.client(u32::MAX);
        client.set_access_duration(Some(access::DAY));
        f.host.paired.write().unwrap().clients[0] = client.clone();
        let renewed = f.session(client.clone(), Role::Stream);
        retire(&f.host, &client.uuid);
        assert!(!renewed.stopping());
    }

    #[test]
    fn access_ends_unchanged_sweep_does_not_need_an_exclusive_lock() {
        let f = Fixture::new();
        f.client(u32::MAX);
        f.host.paired.write().unwrap().clients[0].set_access_duration(Some(access::DAY));
        let read = f.host.paired.read().unwrap();
        let other = f.host.clone();
        let (done, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            sweep(&other);
            done.send(()).unwrap();
        });
        let result = wait.recv_timeout(std::time::Duration::from_secs(3));
        drop(read);
        worker.join().unwrap();
        result.expect("no checkpoint is due");
    }

    #[test]
    fn access_ends_both_screens_and_denies_an_open_connection_without_unpairing() {
        let f = Fixture::new();
        let mut client = f.client(u32::MAX);
        let first = f.session(client.clone(), Role::Stream);
        let second = f.session(client.clone().second_screen(), Role::Stream);
        let connection = f.connection(true);
        assert!(crate::device_access::authenticated(&f.host, &connection, 0).is_ok());
        client.set_access_duration(Some(access::FOUR_HOURS));
        f.host.paired.write().unwrap().clients[0] = client.clone();
        changed(&f.host);
        assert!(!first.stopping() && !second.stopping());
        client.extra.get_mut(access::WINDOW).unwrap()["start"] = 1.into();
        f.host.paired.write().unwrap().clients[0] = client.clone();
        changed(&f.host);
        assert!(first.stopping() && second.stopping());
        assert!(!f.host.device_guests.admits(&first, 0));
        assert!(!f.host.device_guests.full_access(&first));
        assert!(!f.host.device_guests.usb_allowed(&second));
        for permission in [0, 1 << 24, 1 << 25, 1 << 26] {
            assert!(crate::device_access::authenticated(&f.host, &connection, permission).is_err());
        }
        sweep(&f.host);
        assert!(!pending(&f.host));
        let state = butterpollo_session::state::PairedState::load(&f.host.paired_path).unwrap();
        assert_eq!(state.clients.len(), 1);
        assert!(state.clients[0].access_ended());
    }
}
