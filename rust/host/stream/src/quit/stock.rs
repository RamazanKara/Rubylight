//! Execute an unnamed Moonlight Cancel for exactly one recorded start.

use super::{
    AppStop, QuitOutcome, Shared, Ticket, same_device,
    starts::{Claim, Kind},
    stop_player, terminate_refused,
};
use butterpollo_session::state::device_uuid;

/// Resolve the certificate before queueing. The worker must still authenticate
/// and authorize the device, including any revocation in the meantime.
pub fn start_at_receipt(h: &Shared, connection: &crate::tls::Connection) -> Option<Ticket> {
    let paired = h.paired.read().unwrap();
    let client = paired.client_by_certificate(connection.certificate.as_deref()?)?;
    h.starts.latest(&client.uuid)
}

/// An opening start can be signalled even when it holds the launch turn.
/// After publication, never redirect an old receipt to another game.
pub fn cancel_start(h: &Shared, client: &str, ticket: Ticket) -> QuitOutcome {
    let turn = h.transition().ok();
    let start = match h.starts.claim(client, &ticket, turn.is_none()) {
        Claim::Gone => return QuitOutcome::Done,
        Claim::Changed => return QuitOutcome::Changed,
        Claim::Busy => return QuitOutcome::Busy,
        Claim::Stop(start) => start,
    };
    let id = &start.id;
    let device = device_uuid(client);
    match start.kind {
        Kind::Preparing => unreachable!("only a published start needs stopping"),
        Kind::Desktop => return desktop(h, device, id),
        Kind::Coop(session) | Kind::Background(session) => {
            if let Some(player) = h
                .nucleus
                .player_launches()
                .into_iter()
                .find(|p| p.session == session && p.client == device && p.id == *id)
            {
                stop_player(h, &player, false);
                if !player.background {
                    h.nucleus.release_coop(&player);
                }
            }
        }
        Kind::Screen => {
            let mut sessions = h.sessions.lock().unwrap();
            let mine =
                |l: &crate::state::Launch| l.id == *id && same_device(&l.client.uuid, device);
            if let Some(stream) = sessions.active.get(id).filter(|s| mine(&s.launch)) {
                stream.stop();
            }
            if sessions.pending.get(id).is_some_and(mine) {
                let pending = sessions.pending.remove(id);
                drop(sessions);
                drop(pending);
            }
        }
        Kind::Isolated => {
            if let Some(games) = h.background_games.get()
                && let Some(game) = games.latest_start()
                && game.id == *id
                && same_device(&game.client, device)
            {
                let pending = h.sessions.lock().unwrap().stop_separate(&game.client, id);
                drop(pending);
                if !games.quit_at(device, id) {
                    return QuitOutcome::Changed;
                }
            }
        }
        Kind::Work(visit) => {
            if let Some(work) = h.work_runtime.get()
                && !work.cancel_visit(h, device, visit)
            {
                return QuitOutcome::Busy;
            }
        }
    }
    h.starts.finished(device, id);
    QuitOutcome::Done
}

fn desktop(h: &Shared, device: &str, generation: &str) -> QuitOutcome {
    let Some(identity) = h
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .map(crate::state::app_identity)
    else {
        return QuitOutcome::Done;
    };
    if identity.2 != generation || !same_device(&identity.1, device) {
        return QuitOutcome::Changed;
    }
    if terminate_refused(h, device) {
        return QuitOutcome::Refused;
    }
    h.settle_move();
    let canceled = h.sessions.lock().unwrap().stop_host_streams();
    drop(canceled);
    if h.stop_app_if(AppStop::Cancel(device), Some(identity)) {
        QuitOutcome::Done
    } else {
        QuitOutcome::Changed
    }
}
