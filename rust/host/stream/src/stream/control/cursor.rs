//! The device-drawn cursor on the control stream (`butterpollo_input_policy::client_cursor`):
//! the device's request (0x5540), the pointer's shapes (0x5541, reliable, the newest at most
//! every 16 ms) and its positions (0x5542 version 1, unreliable) or, for automatic mouse mode,
//! its whole state (0x5542 version 2). For a state session every pass also reads Windows' own
//! cursor and clip from the injector (`GetCursorInfo` and `GetClipCursor`), on the control
//! loop's existing cadence, never on the frame path. So does a stream that offers positions
//! alone (a Mac's): its pointer stays in the video, and no shape goes out.

use super::super::*;
use super::peer::ControlPeer;
use super::socket::ControlSocket;
use butterpollo_input_policy::client_cursor::{
    CURSOR_POSITION_MESSAGE_TYPE as POSITION, CURSOR_SHAPE_MESSAGE_TYPE as SHAPE,
    CURSOR_SHAPE_REQUEST_MESSAGE_TYPE, OsCursor,
};

/// How a cursor message travels.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Reliable,
    /// Unreliable and unsequenced: never queued behind a 64 KB shape on the reliable channel.
    Unreliable,
}

/// Handles a cursor shape request (0x5540). Returns `true` if `kind` was one.
pub(super) fn handle_cursor_packet(
    h: &Shared,
    control_wake: &Arc<UdpSocket>,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    kind: u16,
    payload: &[u8],
) -> bool {
    if kind != CURSOR_SHAPE_REQUEST_MESSAGE_TYPE {
        return false;
    }
    // The device draws the cursor: the stream leaves it out of the video, and the pass
    // below sends its shapes. Where only positions are offered it stays in the video.
    let Ok(config) = p.config(h, s) else {
        return true;
    };
    let offered = crate::extensions::cursor_shape_for_launch(h, &config, &s.launch);
    let answer = if !offered && crate::extensions::cursor_position(&config) {
        s.client_cursor.on_position_request(payload, p.cursor_owner)
    } else {
        s.client_cursor.on_request(payload, offered, p.cursor_owner)
    };
    match answer {
        Some(enabled) => {
            if enabled && let Some(injector) = p.injector.as_ref() {
                injector.note_client_cursor_enabled();
            }
            tracing::info!(
                client = %s.launch.client.name,
                enabled,
                state = s.client_cursor.state_session(),
                position_only = s.client_cursor.position_session(),
                "client-drawn cursor"
            );
            s.wake_recovery();
            let _ = control_wake.send(&[1]);
        }
        None => tracing::debug!(
            len = payload.len(),
            offered,
            "invalid or unoffered cursor shape request"
        ),
    }
    true
}

/// Sends the device-drawn cursor's queued shape, position or state to `peer_id`.
pub(super) fn send_cursor_updates(
    control_wake: &Arc<UdpSocket>,
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Arc<Session>,
) {
    collect(control_wake, p, s, |p, kind, bytes, delivery| {
        send(host, peer_id, p, s, kind, bytes, delivery)
    })
}

pub(super) fn native_updates(
    control_wake: &Arc<UdpSocket>,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    mut emit: impl FnMut(u16, &[u8]) -> bool,
) {
    // All STATE records are reliable. The compatibility path sends a second
    // copy of mode changes; sending one copy here is enough.
    collect(control_wake, p, s, |_, kind, bytes, delivery| {
        (kind == POSITION && delivery == Delivery::Reliable) || emit(kind, bytes)
    });
}

fn collect(
    control_wake: &Arc<UdpSocket>,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    mut deliver: impl FnMut(&mut ControlPeer, u16, &[u8], Delivery) -> bool,
) {
    // The device-drawn cursor's shapes (0x5541): reliable, the newest at
    // most every 16 ms.
    if s.client_cursor.queued() {
        let shape = s
            .client_cursor
            .take(p.cursor_owner, Instant::now(), |output| {
                let wake = control_wake.clone();
                p.cursor_scale.poll(
                    output,
                    butterpollo_win_display::display::output_scale,
                    move || {
                        let _ = wake.send(&[1]);
                    },
                )
            });
        if let Some(shape) = shape
            && !deliver(p, SHAPE, &shape, Delivery::Reliable)
        {
            s.client_cursor.shape_not_sent(p.cursor_owner);
        }
    }
    // Positions alone: no capture notes the pointer, so this pass reads it.
    if s.client_cursor.position_session()
        && let Some(os) = os_cursor(p)
    {
        s.client_cursor
            .note_position(p.cursor_owner, os, Instant::now());
    }
    // Host cursor position sync (0x5542): unreliable, latest wins, sent only when the client
    // opted in with a v2 CursorShapeRequest.
    if s.client_cursor.pos_queued()
        && let Some(pos) = s.client_cursor.take_position(p.cursor_owner)
    {
        deliver(p, POSITION, &pos, Delivery::Unreliable);
    }
    // Cursor state (0x5542 version 2) for automatic mouse mode: Windows' cursor and clip read
    // now, the capture's pointer as the frame path noted it. A change beyond the position goes
    // reliably as well, with the same seq, so it cannot be lost.
    if s.client_cursor.state_session() {
        let os = os_cursor(p);
        if let Some((state, reliable)) = s.client_cursor.take_state_with_os(p.cursor_owner, os) {
            deliver(p, POSITION, &state, Delivery::Unreliable);
            if reliable {
                deliver(p, POSITION, &state, Delivery::Reliable);
            }
        }
    }
}

/// The system's own cursor, read now.
fn os_cursor(p: &mut ControlPeer) -> Option<OsCursor> {
    let reading = p.injector.as_mut()?.os_cursor()?;
    Some(OsCursor::from_fractions(
        reading.showing,
        reading.position,
        reading.clip,
    ))
}

/// Position and mode changes keep channel zero while a large shape is in flight.
fn send(
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Session,
    kind: u16,
    payload: &[u8],
    delivery: Delivery,
) -> bool {
    let message = match p.encrypt(s, kind, payload) {
        Ok(message) => message,
        Err(e) => {
            tracing::warn!(kind, error = %format!("{e:#}"), "cursor message not encrypted");
            return false;
        }
    };
    let packet = match delivery {
        Delivery::Reliable => PacketKind::Reliable,
        Delivery::Unreliable => PacketKind::AlwaysUnreliable { sequenced: false },
    };
    let peer = host.peer_mut(peer_id);
    let channel = if kind == SHAPE {
        peer.bulk_channel()
    } else {
        0
    };
    if let Err(e) = peer.send(channel, &Packet::new(message, packet)) {
        // A lost unreliable copy is replaced by the next message.
        if delivery == Delivery::Reliable {
            tracing::warn!(kind, error = %e, "cursor message not sent");
        } else {
            tracing::debug!(kind, error = %e, "cursor message not sent");
        }
        return false;
    }
    true
}
