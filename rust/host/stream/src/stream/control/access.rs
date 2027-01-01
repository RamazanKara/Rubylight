//! Reliable warning and clean end on the same ordered channel as termination.
use super::super::*;
use super::peer::ControlPeer;
use super::socket::ControlSocket;
use rubylight_protocol::access::{ACCESS_UPDATE_MESSAGE_TYPE, Notice, WARNING_SECONDS};

pub(super) fn send(
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Session,
    ended: bool,
) {
    let Some(warned) = p.access_warning else {
        return;
    };
    let Some(end) = s.access_end() else { return };
    let notice = if ended {
        Notice::Ended
    } else {
        if warned == end {
            return;
        }
        let left = end.saturating_sub(butterpollo_session::state::access::now());
        if left == 0 || left > u64::from(WARNING_SECONDS) {
            return;
        }
        Notice::Ending(left as u32)
    };
    if let Ok(message) = p.encrypt(s, ACCESS_UPDATE_MESSAGE_TYPE, &notice.encode())
        && host
            .peer_mut(peer_id)
            .send(0, &Packet::new(message, PacketKind::Reliable))
            .is_ok()
    {
        p.access_warning = Some(end);
    }
}
