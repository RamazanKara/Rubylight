//! The launch curtain's state (0x5548) on the control stream: to a stream whose launch asked
//! with `rlLaunchCurtain=1` (`extensions::launch_curtain_stream`), reliable, whenever it changed
//! (`crate::launch_curtain`), starting with the state when the peer first polls. A peer that sent
//! a lifted state is done; the loop's cost is then one atomic read, and never a wait.

use super::super::*;
use super::peer::ControlPeer;
use super::socket::ControlSocket;
use rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE;

/// One peer's curtain: whether its stream asked, the tracker's revision and the sequence it
/// last sent, and whether it sent a lifted state.
#[derive(Default)]
pub(in crate::stream) struct PeerCurtain {
    checked: bool,
    offered: bool,
    revision: Option<u64>,
    sent: Option<u32>,
    done: bool,
}

impl PeerCurtain {
    pub(in crate::stream) fn due(&self, h: &Shared) -> bool {
        !self.done && (!self.checked || self.revision != Some(h.curtain.revision()))
    }
}

/// The state when it changed since this peer last sent it. `emit` returns whether the transport
/// accepted the encoded curtain frame.
pub(in crate::stream) fn poll(
    h: &Shared,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    mut emit: impl FnMut(&mut ControlPeer, &[u8]) -> bool,
) {
    if p.launch_curtain.done {
        return;
    }
    if !p.launch_curtain.checked {
        p.launch_curtain.checked = true;
        p.launch_curtain.offered = p
            .config(h, s)
            .is_ok_and(|config| crate::extensions::launch_curtain_stream(&config, &s.launch));
    }
    if !p.launch_curtain.offered {
        p.launch_curtain.done = true;
        return;
    }
    let revision = h.curtain.revision();
    if p.launch_curtain.revision == Some(revision) {
        return;
    }
    let state = h.curtain.state_for(&s.launch.id);
    if p.launch_curtain.sent == Some(state.sequence) {
        p.launch_curtain.revision = Some(revision);
        return;
    }
    let progress = s.launch.options.extensions.launch_curtain_progress;
    let Some(frame) = state.encode_for(progress) else {
        p.launch_curtain.revision = Some(revision);
        tracing::warn!("launch curtain state does not fit its frame");
        return;
    };
    if !emit(p, &frame) {
        return;
    }
    // Only a state that went is done with: a failed send, the lifted one included, is tried
    // again on the next poll.
    p.launch_curtain.revision = Some(revision);
    p.launch_curtain.sent = Some(state.sequence);
    p.launch_curtain.done = state.phase.lifts();
}

/// The state when it changed since this peer last sent it.
pub(super) fn send(
    h: &Shared,
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Arc<Session>,
) {
    poll(h, p, s, |p, frame| {
        match p.encrypt(s, LAUNCH_CURTAIN_STATE_MESSAGE_TYPE, frame) {
            Ok(message) => {
                if let Err(e) = host
                    .peer_mut(peer_id)
                    .send(0, &Packet::new(message, PacketKind::Reliable))
                {
                    tracing::warn!(error = %e, "launch curtain state not sent");
                    return false;
                }
                true
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "launch curtain state not encrypted");
                false
            }
        }
    });
}
