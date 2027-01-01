//! A running session's USB forwarding: the [`Forwarder`] that asks on its control stream.

use std::sync::Arc;

use super::Session;
use crate::http::HostClient;
use crate::usb::Forwarder;

impl Session {
    /// A [`Forwarder`] that asks on this session's control stream and opens its tunnels to
    /// `host`, the host this session streams from. Hand it every
    /// [`ControlEvent::Usb`](crate::control::ControlEvent::Usb); it ends when dropped.
    pub fn usb_forwarder(
        &self,
        host: Arc<HostClient>,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Forwarder {
        let control = self.control_opt().cloned();
        Forwarder::for_host(host, move |message| control.as_ref().ok_or(super::SendError::Unsupported)?.send(message), changed)
    }

    /// This session goes on with the devices `forwarder` attached before the launch.
    pub fn take_over_usb(&self, forwarder: &Forwarder) {
        let control = self.control_opt().cloned();
        forwarder.join(move |message| control.as_ref().ok_or(super::SendError::Unsupported)?.send(message));
    }
}
