//! Devices that are on the PC before the game: `POST /usb/attach` carries `0x553A` while there is
//! no control stream yet, under the same checks. What it brings belongs to a session of its own,
//! named after the client and the start it announced, until the stream of the launch that named the
//! same start takes it over ([`UsbForwarding::join`]). A device that is late, whose request comes
//! when that stream is up already, is the stream's at once. Without a stream it goes back
//! [`AHEAD_SECS`] after the client's last request for a device, or after its last launch ended
//! without one.

use super::{Registry, Rules, UsbForwarding};
use butterpollo_session::state::Client;
use rubylight_native_api::usb::{AHEAD_SECS, valid_start};
use rubylight_protocol::usb::UsbMessage;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How long a request before the launch waits to hear whether the PC is locked: longer than a
/// stream's control loop may, as the game would start without the device.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The starts announced by each client, by its id: the last one only.
#[derive(Default)]
pub(super) struct Table {
    starts: HashMap<String, Start>,
    /// Somebody calls [`UsbForwarding::sweep_ahead`] until nothing is left.
    watched: bool,
}

struct Start {
    name: String,
    /// The stream that took the devices over.
    stream: Option<String>,
    /// When they go back, unless a launch of the client is under way.
    until: Instant,
    launching: usize,
}

impl Table {
    /// The start `name` of the client `uuid`, begun now when it is new. Its earlier one ends with
    /// that: its name comes back when it has devices no stream took over.
    fn begin(&mut self, uuid: &str, name: &str, until: Instant) -> (&mut Start, Option<String>) {
        let begun = || Start {
            name: name.to_owned(),
            stream: None,
            until,
            launching: 0,
        };
        let start = self.starts.entry(uuid.to_owned()).or_insert_with(begun);
        let earlier = (start.name != name).then(|| std::mem::replace(start, begun()));
        let left = earlier.filter(|earlier| earlier.stream.is_none());
        (start, left.map(|earlier| earlier.name))
    }

    /// `session` ended, and with it the start it had taken over.
    pub(super) fn stream_ended(&mut self, session: &str) {
        self.starts
            .retain(|_, start| start.stream.as_deref() != Some(session));
    }
}

fn session_of(uuid: &str, start: &str) -> String {
    format!("ahead:{uuid}:{start}")
}

/// A launch of a client that brought devices: they stay while it prepares.
pub struct Launching<'a> {
    forwarding: &'a UsbForwarding,
    uuid: String,
    start: String,
}

impl Drop for Launching<'_> {
    fn drop(&mut self) {
        let mut registry = self.forwarding.registry();
        let known = registry.ahead.starts.get_mut(&self.uuid);
        if let Some(start) = known.filter(|start| start.name == self.start) {
            start.launching = start.launching.saturating_sub(1);
            start.until = Instant::now() + Duration::from_secs(AHEAD_SECS);
        }
    }
}

impl UsbForwarding {
    /// A message of `client` for the stream it is about to start, or only the question what the
    /// host has to say. The answers a stream carries are not given here any more.
    pub fn ahead(
        &self,
        client: &Client,
        start: &str,
        message: Option<(u8, Rules, UsbMessage)>,
        now: Instant,
    ) -> Vec<UsbMessage> {
        let mut session = session_of(&client.uuid, start);
        {
            let mut registry = self.registry();
            let asks = matches!(message, Some((_, _, UsbMessage::AttachRequest { .. })));
            let until = now + Duration::from_secs(AHEAD_SECS);
            let known = registry.ahead.starts.get(&client.uuid);
            if !asks && known.is_none_or(|known| known.name != start) {
                return Vec::new();
            }
            let (known, earlier) = registry.ahead.begin(&client.uuid, start, until);
            if let Some(stream) = &known.stream {
                session.clone_from(stream);
            } else if asks {
                known.until = until;
            }
            drop(registry);
            if let Some(earlier) = earlier {
                self.give_back(&client.uuid, &earlier);
            }
        }
        let mut asked = None;
        if let Some(message) = message {
            if let (version, rules, UsbMessage::AttachRequest { request_id, .. }) = &message {
                asked = Some((*version, *rules, *request_id));
            }
            self.message(&session, client, message, LOCK_WAIT);
        }
        // The stream may have come, or another start, while the message was looked at.
        let mut registry = self.registry();
        let now_with = registry
            .ahead
            .starts
            .get(&client.uuid)
            .filter(|known| known.name == start)
            .map(|known| known.stream.clone());
        match now_with {
            Some(None) => {
                drop(registry);
                self.take(&session, now)
            }
            Some(Some(stream)) => {
                registry.hand_over(&session, &stream);
                self.mark_queued();
                Vec::new()
            }
            None => {
                let ended = !registry.ahead.starts.contains_key(&client.uuid);
                drop(registry);
                if ended {
                    // Its stream ended meanwhile: nobody else gives this one back, or reads
                    // what the host has to say about it.
                    drop(self.end_session(&session));
                } else if let Some((version, rules, request_id)) = asked {
                    let back = UsbMessage::Detach { request_id };
                    self.on_message(&session, client, version, rules, back);
                }
                self.give_back(&client.uuid, start);
                Vec::new()
            }
        }
    }

    /// Release pre-launch devices even when a stream never took them over.
    pub fn end_ahead(&self, uuid: &str) {
        let start = self.registry().ahead.starts.remove(uuid);
        if let Some(start) = start
            && start.stream.is_none()
        {
            self.give_back(uuid, &start.name);
        }
    }

    fn give_back(&self, uuid: &str, start: &str) {
        drop(self.end_session(&session_of(uuid, start)));
    }

    /// The stream `session` of the client `uuid` is up, whose launch named `start`: it goes on
    /// with what the client brought for that, and with what is still to come.
    pub fn join(&self, uuid: &str, session: &str, start: Option<&str>) {
        let mut registry = self.registry();
        let known = registry.ahead.starts.get_mut(uuid);
        let Some(known) = known.filter(|known| Some(known.name.as_str()) == start) else {
            return;
        };
        if known.stream.is_some() {
            return;
        }
        known.stream = Some(session.to_owned());
        let ahead = session_of(uuid, &known.name);
        registry.hand_over(&ahead, session);
        self.mark_queued();
    }

    /// Notes that `uuid` launches for the `start` it named: preparing one takes seconds to
    /// minutes, and a device that is late may be asked for only after that.
    pub fn launching(&self, uuid: &str, start: Option<&str>) -> Option<Launching<'_>> {
        let start = start.filter(|start| valid_start(start))?;
        let until = Instant::now() + Duration::from_secs(AHEAD_SECS);
        let mut registry = self.registry();
        let (known, earlier) = registry.ahead.begin(uuid, start, until);
        known.launching += 1;
        drop(registry);
        if let Some(earlier) = earlier {
            self.give_back(uuid, &earlier);
        }
        Some(Launching {
            forwarding: self,
            uuid: uuid.to_owned(),
            start: start.to_owned(),
        })
    }

    /// Whether the caller has to call [`UsbForwarding::sweep_ahead`] about once a second from
    /// now on, until that says nothing is left.
    pub fn needs_sweeper(&self) -> bool {
        let mut registry = self.registry();
        let waiting = registry.ahead.starts.values().any(|s| s.stream.is_none());
        waiting && !std::mem::replace(&mut registry.ahead.watched, true)
    }

    /// Gives back what no stream came for. Returns whether something still waits for one.
    pub fn sweep_ahead(&self, now: Instant) -> bool {
        let mut registry = self.registry();
        let mut over = Vec::new();
        registry.ahead.starts.retain(|uuid, start| {
            let stays = start.stream.is_some() || start.launching > 0 || start.until > now;
            if !stays {
                over.push((uuid.clone(), start.name.clone()));
            }
            stays
        });
        let waiting = registry.ahead.starts.values().any(|s| s.stream.is_none());
        registry.ahead.watched = waiting;
        drop(registry);
        for (uuid, start) in over {
            tracing::info!(
                start,
                "no stream came for the USB devices brought ahead of it"
            );
            self.give_back(&uuid, &start);
        }
        waiting
    }
}

impl Registry {
    /// Makes everything of the session `from` the session `to`'s.
    fn hand_over(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        for attachment in &mut self.attachments {
            if attachment.session == from {
                to.clone_into(&mut attachment.session);
            }
        }
        if let Some(version) = self.versions.remove(from) {
            self.versions.insert(to.to_owned(), version);
        }
        let messages = self.outbox.remove(from).unwrap_or_default();
        self.queue(to, messages);
    }
}
