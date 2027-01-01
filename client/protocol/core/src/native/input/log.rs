//! Both ends of the input log: [`InputSender`] stamps leases and generations and begins rounds,
//! [`InputReceiver`] decides what counts.

use alloc::vec::Vec;

use super::super::datagram::{PartHead, kind, newer};
use super::super::record::Long;
use super::{
    CONTROLLER, CONTROLLERS, Event, Events, InputPart, KEYBOARD, MAX_LONG_EVENT, MOUSE, Place, What,
};
use crate::input_repeat::{Confirm, DecodeError, MAX_LOGGED_BYTES, ReceiverOf, SenderOf, Takes};
use crate::native::MAX_CONTROLLERS;

/// A counter this high ends the round at the next moment with nothing unconfirmed. At 2,000
/// datagrams a second that is after twelve days, with as many left.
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
    /// The log is full. Keep it and all that comes after it, and offer them again after the next
    /// confirmation.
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
}

/// Lease and surface.
type Lease = (u16, u16);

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
    /// The last lease number given out.
    lease: u16,
    /// The last lease the PC granted, or the round's first.
    held: Option<Lease>,
    /// The newest one, as long as the PC hasn't decided.
    asked: Option<Lease>,
    generations: [u16; MAX_CONTROLLERS as usize],
    /// The controllers that are there, each as it arrived.
    arrivals: [Option<What<'static>>; MAX_CONTROLLERS as usize],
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
            held: None,
            asked: None,
            generations: [0; MAX_CONTROLLERS as usize],
            arrivals: [None; MAX_CONTROLLERS as usize],
        };
        sender.begin(1);
        sender
    }
}

impl InputSender {
    /// Begins a round: who is there and where the focus is, in one datagram.
    fn begin(&mut self, round: u16) {
        self.round = round;
        self.number = 0;
        self.log = SenderOf::default();
        self.streamed = 0;
        let arrivals = self.arrivals;
        let there = arrivals.iter().enumerate();
        let there = there.fold(0, |bits, (slot, arrival)| {
            bits | u16::from(arrival.is_some()) << slot
        });
        self.log_edge(CONTROLLERS, 0, 0, What::Controllers(there));
        for (slot, arrival) in arrivals.into_iter().enumerate() {
            if let Some(arrival) = arrival {
                let device = CONTROLLER + slot as u8;
                self.log_edge(device, self.generations[slot], 0, arrival);
            }
        }
        // New numbers, so that a decision still on its way can't be taken for these. The click that
        // asked is too old to count.
        let (held, asked) = (self.held, self.asked);
        if let Some((_, surface)) = held {
            self.focus(surface, 0, None);
            self.held = self.asked.take();
        }
        if let Some((_, surface)) = asked {
            self.focus(surface, 0, None);
        }
    }

    /// The same input over a new connection, whose other end knows nothing of it: begins a round,
    /// as [`Confirmed::NewRound`].
    pub fn restart(&mut self) {
        self.begin(after(self.round));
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
        if !self.log.log_has_room() {
            return Taken::Full;
        }
        self.message.clear();
        self.log.transition(device, &self.packet, &mut self.message);
        self.edges = true;
        self.streamed &= !(1 << device);
        Taken::Logged
    }

    /// The lease or generation the device's next event has.
    fn stamp(&self, device: u8) -> Option<u16> {
        match slot(device) {
            Some(slot) => self.arrivals[slot].map(|_| self.generations[slot]),
            None => self.asked.or(self.held).map(|(lease, _)| lease),
        }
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
            matches!(what, What::Focus { .. } | What::Controllers(_)),
        ) else {
            return Taken::Refused;
        };
        let taken = self.log_edge(device, lease, surface, what);
        if taken == Taken::Logged {
            match what {
                What::Arrival {
                    family,
                    capabilities,
                    buttons,
                    vendor,
                    product,
                } => {
                    self.generations[slot] = lease;
                    self.arrivals[slot] = Some(What::Arrival {
                        family,
                        capabilities,
                        buttons,
                        vendor,
                        product,
                    });
                }
                What::Left => self.arrivals[slot] = None,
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
        Taken::OnStream
    }

    /// Asks for the focus with the next lease: a deliberate click, whose button and place are in
    /// the same edge, or with button 0 none. All that follows has the new lease.
    pub fn focus(&mut self, surface: u16, button: u8, place: Option<Place>) -> Taken {
        let lease = after(self.lease);
        let what = What::Focus {
            keyboard: self.log.count(KEYBOARD),
            button,
            place,
        };
        let taken = self.log_edge(MOUSE, lease, surface, what);
        if taken == Taken::Logged {
            self.lease = lease;
            self.asked = Some((lease, surface));
        }
        taken
    }

    /// The PC's decision ([`super::super::record::Urgent::Focus`]). After a refusal all that
    /// follows has the lease granted before.
    pub fn decided(&mut self, lease: u16, surface: u16, taken: bool) {
        if taken && self.held.is_none_or(|(held, _)| newer(lease, held)) {
            self.held = Some((lease, surface));
        }
        if self.asked.is_some_and(|(asked, _)| asked == lease) {
            self.asked = None;
        }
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
        self.log.motion(dx, dy);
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
    pub fn write(&mut self, out: &mut Vec<u8>) -> bool {
        let Some(number) = self.number.checked_add(1) else {
            return false;
        };
        if !self.log.write(number, &mut self.body) {
            return false;
        }
        self.number = number;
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

    /// The PC's feedback: its round and the newest datagram it applied completely.
    pub fn confirmed(&mut self, round: u16, number: u32) -> Confirmed {
        if round == self.round {
            self.log.confirmed(number.min(self.number));
            let high = self.number.max(self.log.highest()) >= RENEWED;
            if high && self.streamed == 0 && !self.log.pending() {
                self.restart();
                return Confirmed::NewRound;
            }
        } else if round != 0 && newer(round, self.round) {
            self.begin(round);
            return Confirmed::NewRound;
        }
        Confirmed::Here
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
    /// A focus that was refused, and the click with it. Say so on urgent.
    Refused,
}

/// What the receiver needs of the PC.
pub trait Pc {
    /// Whether this device may have the focus on `surface`.
    fn may_focus(&mut self, surface: u16) -> bool;
    /// Gets each device's events in order. A focus that is taken is to be told on urgent as well.
    /// An arrival with the generation and type of the controller already there changes nothing.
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
    /// The lease decided last.
    decided: Option<u16>,
    granted: Option<Lease>,
    /// Each controller's generation.
    controllers: [Option<u16>; MAX_CONTROLLERS as usize],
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
            What::Controllers(_) => false,
            What::Focus { keyboard, .. } => count(KEYBOARD) < keyboard,
            _ => self
                .holds
                .decided
                .is_none_or(|decided| newer(event.lease, decided)),
        }
    }

    fn take(&mut self, device: u8, packet: &[u8]) {
        let Some(mut event) = Event::decode(packet).filter(|event| event.belongs_to(device)) else {
            return;
        };
        let how = match self.holds.judge(device, &mut event, self.pc) {
            Some(how) => how,
            None => return,
        };
        self.pc.apply(device, &event, how);
    }
}

impl Holds {
    /// How an event counts whose turn has come; `None` for not at all.
    fn judge(&mut self, device: u8, event: &mut Event<'_>, pc: &mut impl Pc) -> Option<Applies> {
        if let Some(slot) = slot(device) {
            let generation = &mut self.controllers[slot];
            match event.what {
                What::Arrival { .. } => *generation = Some(event.lease),
                _ if *generation != Some(event.lease) => return None,
                What::Left => *generation = None,
                _ => {}
            }
            return Some(Applies::Whole);
        }
        match event.what {
            What::Controllers(_) => {}
            What::Focus { .. } => {
                self.decided = Some(event.lease);
                if !pc.may_focus(event.surface) {
                    return Some(Applies::Refused);
                }
                self.granted = Some((event.lease, event.surface));
            }
            // A hand's motion goes where the focus is.
            What::Move { .. } => (event.lease, event.surface) = self.granted?,
            _ if self.granted.is_some_and(|(lease, _)| lease == event.lease) => {}
            _ => return event.lets_go().then_some(Applies::Releases),
        }
        Some(Applies::Whole)
    }
}

impl InputReceiver {
    fn start(round: u16) -> Self {
        Self {
            round,
            ..Self::default()
        }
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
            *self = Self::start(epoch);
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

    /// Nothing was heard for 1.0 s and the caller let go of everything held: begins the next
    /// round.
    pub fn release(&mut self) {
        if self.round != 0 {
            *self = Self::start(after(self.round));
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
