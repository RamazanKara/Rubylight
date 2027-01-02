//! The control worker: ENet control peers, input dispatch, feedback and roaming for every
//! session.

mod access;
mod announcements;
mod audio;
mod clipboard;
mod cursor;
mod devices;
mod event_loop;
mod extensions;
mod guests;
mod haptics;
mod input;
mod input_repeat;
mod isolated;
mod joined_pads;
mod launch_curtain;
mod monitor_switch;
pub use devices::InputDesk;
mod peer;
mod ps_speaker;
mod qos;
mod quick_suspend;
mod running_game;
mod socket;

pub use haptics::{RUMBLE_DATA, RUMBLE_TRIGGER_DATA, feedback_packets};
pub use input::{PadsWait, attach_pads, controllers_back, controllers_wait};

#[cfg(test)]
pub(super) use extensions::server_command;
#[cfg(test)]
pub(super) use haptics::{
    FEEDBACK_CHANNEL, MOTION_EVENT_REQUEST, PadSends, RUMBLE_MARKER, RumbleForwarded,
    haptics_negotiated, motion_requests, motion_requests_at_rate, pad_reports,
};
#[cfg(test)]
pub(super) use input::{
    INPUT_OVERFLOW, INPUT_QUEUE, drop_uninjectable_input, first_steam_attributes_refusal,
    hold_pad_input, queue_input,
};
#[cfg(test)]
pub(super) use monitor_switch::monitor_switch_allowed;
pub(super) use peer::ControlPeer;
#[cfg(test)]
pub(super) use peer::{PeerConfig, ScaleLookup};
pub(super) use socket::ControlSocket;
#[cfg(test)]
pub(super) use socket::{
    CONTROL_EVENT_LIMIT, ControlLoopConfig, SWALLOWED_PER_RECEIVE, UNATTENDED_SWEEP,
    UnattendedSweep, control_wait_timeout, end_unattended_sessions, expects_enet_control,
    expire_controllers,
};
