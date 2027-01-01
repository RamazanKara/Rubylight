//! Both ends of the input log: [`InputSender`] stamps leases and generations and begins rounds,
//! [`InputReceiver`] says what counts.

use alloc::vec::Vec;

use super::super::datagram::{PartHead, kind, newer};
use super::super::record::Long;
use super::{
    CONTROLLER, CONTROLLERS, Event, Events, InputPart, KEYBOARD, MARKER, MAX_LONG_EVENT, MOUSE,
    Place, What,
};
use crate::input_repeat::{Confirm, DecodeError, MAX_LOGGED_BYTES, ReceiverOf, SenderOf, Takes};
use crate::native::MAX_CONTROLLERS;

/// A counter this high ends the round. At 2,000 datagrams a second that is after twelve days, with
/// as many left.
const RENEWED: u32 = 1 << 31;

fn slot(device: u8) -> Option<usize> {
    let slot = device.wrapping_sub(CONTROLLER);
    (slot < MAX_CONTROLLERS).then_some(usize::from(slot))
}

/// The round or lease after `number`; 0 is none.
fn after(number: u16) -> u16 {
    number.checked_add(1).unwrap_or(1)
}

/// What became of an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// It is in the log.
    Logged,
    /// A long one: its record was appended for the text stream.
    OnStream,
    /// The log is full, or the round is ending. Keep it and all that comes after it, and offer them
    /// again after the next confirmation.
    Full,
    /// Not an edge of that device, out of range, for a controller that isn't there, or before the
    /// first focus. Never offer it again.
    Refused,
}

/// What a confirmation said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmed {
    /// The datagrams up to it are done with, or it is an old one.
    Here,
    /// A round began: the PC let go of everything, or a counter neared its end. Now set the state
    /// of everything held.
    NewRound,
    /// Close the connection with this application error and release held input.
    Close(u32),
}

/// A controller that is there: its events as they were sent, for the next round.
struct Controller {
    arrival: Vec<u8>,
    attributes: Option<Vec<u8>>,
}

/// Nightjar's end.
pub struct InputSender {
    round: u16,
    number: u32,
    log: SenderOf<Events>,
    /// An edge was logged since the last datagram.
    edges: bool,
    /// Devices whose last edge went over the text stream, as bits.
    streamed: u64,
    packet: Vec<u8>,
    message: Vec<u8>,
    body: Vec<u8>,
    /// The last focus: its lease, 0 before the first, and its surface.
    lease: u16,
    // A round confirmation can arrive before the reliable FocusLost.
    // Only an automatic resume inherits the previous lease's revocation.
    resumed_from: Option<u16>,
    surface: Option<u16>,
    lost: bool,
    /// High-water mark, monotonic deadline and whether we already tried recovery.
    applied: u32,
    deadline: Option<u64>,
    recovering: bool,
    generations: [u16; MAX_CONTROLLERS as usize],
    controllers: [Option<Controller>; MAX_CONTROLLERS as usize],
    /// The round ends once every edge is confirmed. The mouse's motion since, for the next one.
    ending: Option<(i32, i32)>,
}

impl Default for InputSender {
    fn default() -> Self {
        let mut sender = Self {
            round: 0,
            number: 0,
            log: SenderOf::default(),
            edges: false,
            streamed: 0,
            packet: Vec::with_capacity(MAX_LOGGED_BYTES),
            message: Vec::new(),
            body: Vec::with_capacity(256),
            lease: 0,
            resumed_from: None,
            surface: None,
            lost: false,
            applied: 0,
            deadline: None,
            recovering: false,
            generations: [0; MAX_CONTROLLERS as usize],
            controllers: Default::default(),
            ending: None,
        };
        sender.begin(1, false, &mut Vec::new());
        sender
    }
}

impl InputSender {
    /// Begins a round: who is there and where the focus is, in one datagram. The controllers'
    /// attributes go to `stream`.
    fn begin(&mut self, round: u16, reset: bool, stream: &mut Vec<u8>) {
        self.round = round;
        self.number = 0;
        self.applied = 0;
        self.deadline = None;
        self.log = SenderOf::default();
        self.streamed = 0;
        self.ending = None;
        let controllers = core::mem::take(&mut self.controllers);
        let there = controllers.iter().enumerate();
        let there = there.fold(0, |bits, (slot, controller)| {
            bits | u16::from(controller.is_some()) << slot
        });
        if reset {
            self.log_edge(CONTROLLERS, 0, 0, What::Reset);
        }
        self.log_edge(CONTROLLERS, 0, 0, What::Controllers(there));
        for (device, controller) in (CONTROLLER..).zip(&controllers) {
            let Some(controller) = controller else {
                continue;
            };
            self.packet.clone_from(&controller.arrival);
            self.log_packet(device);
            if let Some(attributes) = &controller.attributes {
                self.packet.clone_from(attributes);
                self.stream_packet(device, stream);
            }
        }
        self.controllers = controllers;
        if self.lost {
            self.surface = None;
        } else if let Some(surface) = self.surface {
            let previous = self.lease;
            self.resumed_from = Some(previous);
            self.lease = after(previous);
            self.log_edge(MOUSE, self.lease, surface, What::Resume(previous));
        }
    }

    /// The current input round number.
    pub fn round(&self) -> u16 {
        self.round
    }

    /// Drop a controller that left while offline before a new round re-announces it.
    pub fn forget_controller(&mut self, controller: u8) {
        if let Some(device) = CONTROLLER.checked_add(controller)
            && let Some(slot) = slot(device)
        {
            self.controllers[slot] = None;
        }
    }

    /// The same input over a new connection, whose other end knows nothing of it: begins a round,
    /// as [`Confirmed::NewRound`]. `stream` is the text stream, for the controllers' attributes.
    pub fn restart(&mut self, stream: &mut Vec<u8>) {
        self.recovering = false;
        self.begin(after(self.round), false, stream);
    }

    /// Encodes an event into `packet`; false for one that isn't `device`'s or is out of range.
    fn encode(&mut self, device: u8, event: &Event<'_>) -> bool {
        self.packet.clear();
        event.belongs_to(device) && event.in_range() && {
            event.encode_into(&mut self.packet);
            true
        }
    }

    fn log_edge(&mut self, device: u8, lease: u16, surface: u16, what: What<'_>) -> Taken {
        let event = Event {
            lease,
            surface,
            what,
        };
        if !event.can_be_edge()
            || !self.encode(device, &event)
            || self.packet.len() > MAX_LOGGED_BYTES
        {
            return Taken::Refused;
        }
        if self.ending.is_some() || !self.log.log_has_room() {
            return Taken::Full;
        }
        self.log_packet(device);
        Taken::Logged
    }

    fn log_packet(&mut self, device: u8) {
        self.message.clear();
        self.log.transition(device, &self.packet, &mut self.message);
        self.edges = true;
        self.streamed &= !(1 << device);
    }

    /// The lease or generation the device's next event has.
    fn stamp(&self, device: u8) -> Option<u16> {
        match slot(device) {
            Some(slot) => self.controllers[slot]
                .is_some()
                .then_some(self.generations[slot]),
            None => self.surface.map(|_| self.lease),
        }
    }

    /// A scheduler must keep its next edge while this is false.
    pub fn ready(&self) -> bool {
        // The first deliberate press after a lost lease also emits a focus edge.
        self.ending.is_none() && self.log.spare_edges() > usize::from(self.lost)
    }

    /// The incarnation to use on the state and feedback paths.
    pub fn generation(&self, controller: u8) -> Option<u16> {
        let device = CONTROLLER.checked_add(controller)?;
        slot(device)?;
        self.stamp(device)
    }

    /// Numbers an edge and logs it. `surface` is where it happened, for a controller's contact its
    /// touchpad. The focus has [`Self::focus`], long text and attributes have [`Self::long_edge`].
    pub fn edge(&mut self, device: u8, surface: u16, what: What<'_>) -> Taken {
        let (slot, lease) = match (slot(device), what) {
            (Some(slot), What::Arrival { .. }) => (slot, Some(after(self.generations[slot]))),
            (slot, _) => (slot.unwrap_or(0), self.stamp(device)),
        };
        let (Some(lease), false) = (
            lease,
            matches!(
                what,
                What::Focus { .. } | What::Controllers(_) | What::Reset | What::Resume(_)
            ),
        ) else {
            return Taken::Refused;
        };
        let taken = self.log_edge(device, lease, surface, what);
        if taken == Taken::Logged {
            match what {
                What::Arrival { .. } => {
                    self.generations[slot] = lease;
                    self.controllers[slot] = Some(Controller {
                        arrival: self.packet.clone(),
                        attributes: None,
                    });
                }
                What::Left => self.controllers[slot] = None,
                _ => {}
            }
        }
        taken
    }

    /// [`Self::edge`] for text and attributes of up to [`super::MAX_LONG`] bytes: what is too long
    /// for the log becomes a record for the text stream, appended to `stream`.
    pub fn long_edge(
        &mut self,
        device: u8,
        surface: u16,
        what: What<'_>,
        stream: &mut Vec<u8>,
    ) -> Taken {
        let Some(lease) = self.stamp(device) else {
            return Taken::Refused;
        };
        let event = Event {
            lease,
            surface,
            what,
        };
        if !matches!(what, What::Text(_) | What::Attributes(_)) || !self.encode(device, &event) {
            return Taken::Refused;
        }
        if self.packet.len() <= MAX_LOGGED_BYTES {
            return self.edge(device, surface, what);
        }
        if self.ending.is_some() {
            return Taken::Full;
        }
        if let (Some(slot), What::Attributes(_)) = (slot(device), what)
            && let Some(controller) = &mut self.controllers[slot]
        {
            controller.attributes = Some(self.packet.clone());
        }
        self.stream_packet(device, stream);
        Taken::OnStream
    }

    fn stream_packet(&mut self, device: u8, stream: &mut Vec<u8>) {
        debug_assert!(self.packet.len() <= MAX_LONG_EVENT);
        let number = self.log.elsewhere(device, &self.packet);
        self.streamed |= 1 << device;
        let written = Long {
            round: self.round,
            device,
            number,
            event: &self.packet,
        }
        .encode_into(stream);
        debug_assert!(written);
    }

    /// The focus goes to `surface` with the next lease: a deliberate click, whose button and place
    /// are in the same edge, or with button 0 none. All that follows has the new lease. States of
    /// the old one that still wait are dropped; set what is held anew.
    pub fn focus(&mut self, surface: u16, button: u8, place: Option<Place>) -> Taken {
        let lease = after(self.lease);
        let what = What::Focus {
            keyboard: self.log.count(KEYBOARD),
            button,
            place,
        };
        let taken = self.log_edge(MOUSE, lease, surface, what);
        if taken == Taken::Logged {
            (self.lease, self.surface) = (lease, Some(surface));
            self.resumed_from = None;
            self.lost = false;
            for device in KEYBOARD..CONTROLLER {
                self.log.forget(device);
            }
        }
        taken
    }

    /// The PC's news ([`super::super::record::Urgent::FocusLost`]): the surface that hasn't the
    /// focus. Only a deliberate [`Self::focus`] may ask again. `None` when a later focus has
    /// overtaken it. Still send releases in this round, but never try to restore this lease.
    pub fn lost(&mut self, lease: u16) -> Option<u16> {
        if (lease != self.lease && self.resumed_from != Some(lease)) || self.surface.is_none() {
            return None;
        }
        self.lost = true;
        self.surface
    }

    /// Sets the newest value of a state. `repeat` keeps it in every datagram until it is
    /// confirmed; a sensor's reading goes without. False for what is no state of `device`, and
    /// where [`Self::edge`] refuses.
    pub fn state(&mut self, device: u8, surface: u16, what: What<'_>, repeat: bool) -> bool {
        let Some(lease) = self.stamp(device) else {
            return false;
        };
        let event = Event {
            lease,
            surface,
            what,
        };
        event.can_be_state()
            && self.encode(device, &event)
            && self.log.state(device, &self.packet, repeat)
    }

    /// Adds relative mouse motion.
    pub fn motion(&mut self, dx: i32, dy: i32) {
        match &mut self.ending {
            Some((x, y)) => (*x, *y) = (x.wrapping_add(dx), y.wrapping_add(dy)),
            None => self.log.motion(dx, dy),
        }
    }

    /// Whether something was added that no datagram has carried: send one now.
    pub fn fresh(&self) -> bool {
        self.log.fresh()
    }

    /// How long after the last datagram to send the next; `None` with nothing to repeat.
    pub fn repeat_after_ms(&self) -> Option<u32> {
        self.log.repeat_after_ms()
    }

    /// Appends the next datagram's sealed part, head and all. False, with `out` as it was, when
    /// there is nothing to send.
    pub fn write(&mut self, now_ms: u64, out: &mut Vec<u8>) -> bool {
        let Some(number) = self.number.checked_add(1) else {
            return false;
        };
        if !self.log.write(number, &mut self.body) {
            return false;
        }
        self.number = number;
        if self.log.pending() {
            self.deadline.get_or_insert(now_ms.saturating_add(1000));
        }
        if core::mem::take(&mut self.edges) {
            self.log.left_alone();
        }
        let head = PartHead {
            kind: kind::INPUT,
            epoch: self.round,
            ..Default::default()
        };
        out.extend_from_slice(&head.encode());
        out.extend_from_slice(&number.to_le_bytes());
        out.extend_from_slice(&self.body);
        true
    }

    /// Schedule [Self::timeout] for this monotonic millisecond, even without feedback.
    pub fn deadline_ms(&self) -> Option<u64> {
        self.deadline
    }

    /// Check after a retry timer fires. Send the first part of a new round immediately.
    pub fn timeout(&mut self, now_ms: u64, stream: &mut Vec<u8>) -> Confirmed {
        if self.deadline.is_none_or(|due| now_ms < due) {
            return Confirmed::Here;
        }
        if self.recovering {
            return Confirmed::Close(super::super::stream::close::INPUT_STALLED);
        }
        self.recovering = true;
        self.begin(after(self.round), true, stream);
        Confirmed::NewRound
    }

    /// The PC's feedback: its round and the newest datagram it applied completely. `stream` is the
    /// text stream, for the controllers' attributes in a new round.
    pub fn confirmed(
        &mut self,
        now_ms: u64,
        round: u16,
        number: u32,
        stream: &mut Vec<u8>,
    ) -> Confirmed {
        if round == self.round {
            let number = number.min(self.number);
            if number > self.applied {
                self.applied = number;
                self.log.confirmed(number);
                // Once renewal blocks new edges, even slow forward progress must not
                // keep a release waiting for more than a second.
                if self.ending.is_none() {
                    self.deadline = self.log.pending().then(|| now_ms.saturating_add(1000));
                }
                self.recovering = false;
            }
            if self.ending.is_none() && self.number.max(self.log.highest()) >= RENEWED {
                self.ending = Some((0, 0));
                self.deadline.get_or_insert(now_ms.saturating_add(1000));
            }
            let Some((dx, dy)) = self.ending else {
                return self.timeout(now_ms, stream);
            };
            // Confirmed, an edge that does nothing says that the long one before it is there.
            while self.streamed != 0 && self.log.log_has_room() {
                self.packet.clear();
                self.packet.extend_from_slice(&MARKER);
                self.log_packet(self.streamed.trailing_zeros() as u8);
            }
            if self.streamed == 0 && self.log.settled() {
                self.begin(after(self.round), self.lost, stream);
                self.log.motion(dx, dy);
                return Confirmed::NewRound;
            }
        } else if round != 0 && newer(round, self.round) {
            self.begin(round, false, stream);
            return Confirmed::NewRound;
        }
        self.timeout(now_ms, stream)
    }
}

/// How an event counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    Whole,
    /// It has a lease that doesn't hold: it only lets go of what it says isn't held any more,
    /// wherever that was pressed, and does nothing else. A [`What::HeldKeys`] with `more` lets go
    /// of nothing.
    Releases,
}

/// What the receiver needs of the PC.
pub trait Pc {
    /// Decides on a focus or revalidates the same surface incarnation on resume. Each surface
    /// id names one incarnation for the session. True: the surface has the focus, and the click is
    /// done. False, for a surface that is gone or not this device's, or a place of an old revision:
    /// nothing has the focus and nothing was clicked, which is to be told on urgent
    /// ([`super::super::record::Urgent::FocusLost`]).
    fn focus(&mut self, lease: u16, surface: u16, button: u8, place: Option<Place>) -> bool;
    /// An automatic resume was refused by the log. Tell Nightjar via FocusLost.
    fn lost(&mut self, lease: u16);
    /// A packet under an old lease or for a controller no longer here.
    fn rejected(&mut self) {}
    /// Gets each device's other events in order. Reset releases all held input before replay.
    /// An arrival with the generation and type of the controller already there, and attributes
    /// it has, change nothing.
    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies);
}

/// What became of a record from the text stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LongRead {
    /// Applied, or of an older round or already there: read on.
    Done,
    /// What comes before it is still missing. Keep it, read no further, and offer it again after
    /// the next datagram.
    Early,
}

/// The PC's end.
#[derive(Default)]
pub struct InputReceiver {
    /// 0 before the first part.
    round: u16,
    log: ReceiverOf<Events>,
    holds: Holds,
}

/// Whose events count, in this round.
#[derive(Default)]
struct Holds {
    /// The last focus, and its surface while that has it.
    lease: Option<u16>,
    surface: Option<u16>,
    /// The only grant a resume can name. Surface ids are never reused in a session.
    previous: Option<(u16, u16)>,
    /// Each controller's generation.
    controllers: [Option<u16>; MAX_CONTROLLERS as usize],
    // Remember departures until the end of the round as well.
    announced: [u16; MAX_CONTROLLERS as usize],
}

struct Gate<'a, P> {
    holds: &'a mut Holds,
    pc: &'a mut P,
}

impl<P: Pc> Takes for Gate<'_, P> {
    fn waits(&mut self, device: u8, packet: &[u8], count: impl Fn(u8) -> u32) -> bool {
        // All but a controller's, whose arrival came before it on the same device.
        let (CONTROLLERS..CONTROLLER, Some(event)) = (device, Event::decode(packet)) else {
            return false;
        };
        match event.what {
            What::Controllers(_) | What::Reset | What::Resume(_) => false,
            What::Focus { keyboard, .. } => count(KEYBOARD) < keyboard,
            _ => self
                .holds
                .lease
                .is_none_or(|lease| newer(event.lease, lease)),
        }
    }

    fn take(&mut self, device: u8, packet: &[u8]) {
        let Some(mut event) = Event::decode(packet).filter(|event| event.belongs_to(device)) else {
            return;
        };
        if matches!(event.what, What::Focus { .. } | What::Resume(_)) {
            let previous = self.holds.previous.take();
            let taken = match event.what {
                What::Focus { button, place, .. } => {
                    self.pc.focus(event.lease, event.surface, button, place)
                }
                What::Resume(old) if previous == Some((old, event.surface)) => {
                    self.pc.focus(event.lease, event.surface, 0, None)
                }
                _ => {
                    self.pc.lost(event.lease);
                    false
                }
            };
            self.holds.lease = Some(event.lease);
            self.holds.surface = taken.then_some(event.surface);
        } else if let Some(how) = self.holds.judge(device, &mut event) {
            self.pc.apply(device, &event, how);
        } else {
            self.pc.rejected();
        }
    }
}

impl Holds {
    /// How an event counts whose turn has come; `None` for not at all.
    fn judge(&mut self, device: u8, event: &mut Event<'_>) -> Option<Applies> {
        if let Some(slot) = slot(device) {
            let generation = &mut self.controllers[slot];
            match event.what {
                What::Arrival { .. } => {
                    let last = self.announced[slot];
                    if event.lease == 0 || last != 0 && !newer(event.lease, last) {
                        return None;
                    }
                    self.announced[slot] = event.lease;
                    *generation = Some(event.lease);
                }
                _ if *generation != Some(event.lease) => return None,
                What::Left => *generation = None,
                _ => {}
            }
            return Some(Applies::Whole);
        }
        match event.what {
            What::Controllers(_) | What::Reset => {}
            // A hand's motion goes where the focus is.
            What::Move { .. } => (event.lease, event.surface) = (self.lease?, self.surface?),
            _ if self.surface.is_some() && self.lease == Some(event.lease) => {}
            _ => return event.lets_go().then_some(Applies::Releases),
        }
        Some(Applies::Whole)
    }
}

impl InputReceiver {
    /// Only this focus can be named by a Resume after the host releases
    /// its workers. An unfocus or a refused focus leaves nothing to save.
    pub fn resumable_focus(&self) -> Option<(u16, u16)> {
        self.holds
            .lease
            .zip(self.holds.surface)
            .or(self.holds.previous)
    }

    /// The original session returned on a new connection. No event,
    /// controller, or held state crosses over. Its first round must still
    /// name the previous lease and earn focus again on the same surface.
    pub fn returning(previous: Option<(u16, u16)>) -> Self {
        Self {
            holds: Holds {
                previous,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn start(&mut self, round: u16) {
        let previous = if self.round == 0 {
            self.holds.previous
        } else {
            self.holds.lease.zip(self.holds.surface)
        };
        *self = Self::default();
        self.round = round;
        self.holds.previous = previous;
    }

    /// Whether `round` is one this end hasn't begun.
    fn ahead(&self, round: u16) -> bool {
        round != 0 && (self.round == 0 || newer(round, self.round))
    }

    /// Applies a part that was opened for the first time, `epoch` from its head; one of a newer
    /// round begins that. `Ok(None)` for an older round's: send feedback now, it names the round
    /// that holds.
    pub fn part(
        &mut self,
        epoch: u16,
        part: &InputPart<'_>,
        pc: &mut impl Pc,
    ) -> Result<Option<Confirm>, DecodeError> {
        if self.ahead(epoch) {
            self.start(epoch);
        }
        if epoch != self.round || epoch == 0 {
            return Ok(None);
        }
        let holds = &mut self.holds;
        self.log
            .datagram_to(part.number, part.body, &mut Gate { holds, pc })
            .map(Some)
    }

    /// Applies a record from the text stream when its turn has come.
    pub fn long(&mut self, long: &Long<'_>, pc: &mut impl Pc) -> LongRead {
        if self.ahead(long.round) {
            return LongRead::Early;
        }
        let count = self.log.count(long.device);
        if long.round != self.round || long.number <= count {
            return LongRead::Done;
        }
        let holds = &mut self.holds;
        if long.number - 1 == count
            && self
                .log
                .elsewhere(long.device, long.event, &mut Gate { holds, pc })
        {
            LongRead::Done
        } else {
            LongRead::Early
        }
    }

    /// The surface with the focus is gone, or the PC gave the focus away: nothing has it now. The
    /// lease to tell Nightjar.
    pub fn unfocus(&mut self) -> Option<u16> {
        self.holds
            .surface
            .take()
            .and(self.holds.lease)
            .or_else(|| self.holds.previous.take().map(|(lease, _)| lease))
    }

    /// Nothing was heard for 1.0 s and the caller let go of everything held: begins the next
    /// round.
    pub fn release(&mut self) {
        if self.round != 0 {
            self.start(after(self.round));
        }
    }

    /// For the feedback: the round, 0 before the first, and the newest datagram applied
    /// completely.
    pub fn applied(&self) -> (u16, u32) {
        (self.round, self.log.confirmed())
    }
}

#[cfg(test)]
mod tests;

#[test]
fn native_input_bad_arrival_does_not_replace_a_live_pad() {
    let mut holds = Holds::default();
    let mut event = Event {
        lease: 2,
        surface: 0,
        what: What::Arrival {
            family: 0,
            capabilities: 0,
            buttons: 0,
            vendor: 0,
            product: 0,
        },
    };
    assert!(holds.judge(CONTROLLER, &mut event).is_some());
    for stale in [0, 1, 2] {
        event.lease = stale;
        assert!(holds.judge(CONTROLLER, &mut event).is_none());
    }
    let mut left = Event {
        lease: 2,
        surface: 0,
        what: What::Left,
    };
    assert!(holds.judge(CONTROLLER, &mut left).is_some());
    assert!(holds.judge(CONTROLLER, &mut event).is_none());
    event.lease = 3;
    assert!(holds.judge(CONTROLLER, &mut event).is_some());
}
