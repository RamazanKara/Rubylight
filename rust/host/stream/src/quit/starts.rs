//! A device's launch order. Capture a single identity at receipt, before
//! the request is queued. Never hold this lock while calling a provider.

use butterpollo_session::state::device_uuid;
use butterpollo_win_io::process::CommandCancellation;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Signal = Arc<CommandCancellation>;
type End = Arc<OnceLock<Instant>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Preparing,
    Desktop,
    Coop(u32),
    Background(u32),
    Isolated,
    Screen,
    Work(u64),
}

/// The receipt carries no cancellation handle or snapshot of other games.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    seq: u64,
    pub(super) kind: Kind,
    pub(super) id: String,
}

#[cfg_attr(test, derive(Clone))]
enum State {
    /// Only an explicit Cancel releases an already admitted seat. The
    /// preparation signal alone also covers interruptions that keep it.
    Opening(Option<Signal>, Arc<AtomicBool>),
    Running,
    Held,
    Ended(Instant),
}

#[cfg_attr(test, derive(Clone))]
struct Start {
    ticket: Ticket,
    state: State,
    /// The helper can end on its own thread, long before the next reap.
    end: Option<End>,
    /// Second screens and Work visits live only as long as their stream.
    stream: Option<std::sync::Weak<AtomicBool>>,
}

impl Start {
    fn ended(&self) -> Option<Instant> {
        match self.state {
            State::Ended(at) => Some(at),
            _ => self.end.as_ref()?.get().copied(),
        }
    }

    fn keep(&self, now: Instant) -> bool {
        self.stream.as_ref().is_none_or(|s| s.strong_count() > 0)
            && self.ended().is_none_or(|at| {
                matches!(self.ticket.kind, Kind::Coop(_))
                    && now.saturating_duration_since(at) < Duration::from_secs(30)
            })
    }
}

#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Book {
    next: u64,
    devices: BTreeMap<String, Vec<Start>>,
    /// The preparation holding the host launch turn. Co-op and isolated
    /// starts can still be opening after giving back that turn.
    pub(crate) preparing: Option<(String, Signal)>,
}

pub(super) enum Claim {
    Gone,
    Changed,
    Busy,
    Stop(Ticket),
}

impl Book {
    fn list(&mut self, device: &str, now: Instant) -> Option<&mut Vec<Start>> {
        let list = self.devices.get_mut(device_uuid(device))?;
        list.retain(|start| start.keep(now));
        Some(list)
    }

    fn push(&mut self, device: &str, kind: Kind, id: String, state: State) -> u64 {
        self.next += 1;
        let seq = self.next;
        let list = self
            .devices
            .entry(device_uuid(device).to_owned())
            .or_default();
        list.push(Start {
            ticket: Ticket { seq, kind, id },
            state,
            end: None,
            stream: None,
        });
        seq
    }

    fn publish(&mut self, device: &str, seq: u64, kind: Kind, id: &str) -> bool {
        let Some(list) = self.devices.get_mut(device_uuid(device)) else {
            return false;
        };
        if list.iter().any(|s| {
            s.ticket.seq > seq
                && same_slot(s.ticket.kind, kind)
                && !matches!(s.state, State::Opening(..))
        }) {
            return false;
        }
        let Some(start) = list.iter_mut().find(|s| s.ticket.seq == seq) else {
            return false;
        };
        if let State::Opening(Some(signal), _) = &start.state
            && signal.requested()
        {
            return false;
        }
        // A resume supersedes the older instance, never a later start that
        // happened to finish first while our launch had given up the turn.
        start.ticket.kind = kind;
        start.ticket.id = id.to_owned();
        start.state = State::Running;
        list.retain(|s| s.ticket.seq >= seq || !same_slot(s.ticket.kind, kind));
        true
    }

    fn claim(&mut self, device: &str, ticket: &Ticket, busy: bool, now: Instant) -> Claim {
        let Some(list) = self.list(device, now) else {
            return Claim::Gone;
        };
        let Some(start) = list.last() else {
            return Claim::Gone;
        };
        if start.ticket.seq > ticket.seq {
            return Claim::Changed;
        }
        if start.ticket.seq < ticket.seq || start.ended().is_some() {
            return Claim::Gone;
        }
        if let State::Opening(signal, quit) = &start.state {
            let Some(signal) = signal else {
                return Claim::Busy;
            };
            quit.store(true, Ordering::Release);
            if signal.cancel().is_err() {
                quit.store(false, Ordering::Release);
                return Claim::Busy;
            }
            // Publishing checks the same entry under this lock. Even if
            // preparation passed its last stop check, it cannot publish.
            return Claim::Gone;
        }
        if busy {
            return Claim::Busy;
        }
        Claim::Stop(start.ticket.clone())
    }
}

fn same_slot(a: Kind, b: Kind) -> bool {
    matches!(
        (a, b),
        (Kind::Coop(_), Kind::Coop(_))
            | (Kind::Background(_), Kind::Background(_))
            | (Kind::Work(_), Kind::Work(_))
    ) || a == b
}

#[derive(Default)]
pub(crate) struct Starts(Mutex<Book>);

impl Starts {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Book> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn begin(self: &Arc<Self>, device: &str, signal: Option<Signal>) -> Opening {
        let mut book = self.lock();
        book.preparing = signal.clone().map(|handle| (device.to_owned(), handle));
        self.open(&mut book, device, signal)
    }

    pub(crate) fn work(self: &Arc<Self>, device: &str) -> Opening {
        let signal = CommandCancellation::new().ok().map(Arc::new);
        self.open(&mut self.lock(), device, signal)
    }

    fn open(self: &Arc<Self>, book: &mut Book, device: &str, signal: Option<Signal>) -> Opening {
        let quit = Arc::new(AtomicBool::new(false));
        let seq = book.push(
            device,
            Kind::Preparing,
            String::new(),
            State::Opening(signal, quit.clone()),
        );
        Opening {
            quit,
            starts: self.clone(),
            device: device_uuid(device).to_owned(),
            seq,
        }
    }

    /// The same generation can return to the foreground or change owners.
    /// A queued Cancel from before that change must not follow it.
    pub(crate) fn foreground(&self, previous: &str, owner: &str, generation: &str) {
        let mut book = self.lock();
        if let Some(list) = book.devices.get_mut(device_uuid(previous)) {
            list.retain(|s| s.ticket.id != generation);
        }
        if !owner.is_empty() {
            let seq = book.push(owner, Kind::Desktop, generation.to_owned(), State::Running);
            book.publish(owner, seq, Kind::Desktop, generation);
        }
    }

    pub(crate) fn latest(&self, device: &str) -> Option<Ticket> {
        Some(
            self.lock()
                .list(device, Instant::now())?
                .last()?
                .ticket
                .clone(),
        )
    }

    pub(crate) fn last_coop(&self, device: &str) -> Option<u32> {
        let mut book = self.lock();
        let latest = book
            .list(device, Instant::now())?
            .iter()
            .rev()
            .find(|s| !matches!(s.state, State::Opening(..)))?;
        match latest.ticket.kind {
            Kind::Coop(session) => Some(session),
            _ => None,
        }
    }

    pub(crate) fn seated(&self, device: &str, launch: &str, kind: Kind, end: End) {
        let mut book = self.lock();
        let current = book.devices.get_mut(device_uuid(device)).and_then(|list| {
            list.iter_mut()
                .find(|s| s.ticket.id == launch && matches!(s.state, State::Opening(..)))
        });
        if let Some(start) = current {
            start.ticket.kind = kind;
            start.end = Some(end);
        } else {
            // A direct admission (including a host-side join) already owns the seat.
            let seq = book.push(device, kind, launch.to_owned(), State::Running);
            book.publish(device, seq, kind, launch);
            book.devices
                .get_mut(device_uuid(device))
                .unwrap()
                .last_mut()
                .unwrap()
                .end = Some(end);
        }
    }

    pub(crate) fn left(&self, device: &str, id: &str) {
        if let Some(list) = self.lock().devices.get_mut(device_uuid(device))
            && let Some(start) = list.iter_mut().find(|s| s.ticket.id == id)
            && matches!(start.state, State::Running)
        {
            start.state = State::Held;
        }
    }

    pub(crate) fn remove(&self, device: &str, id: &str) {
        if let Some(list) = self.lock().devices.get_mut(device_uuid(device)) {
            list.retain(|s| s.ticket.id != id);
        }
    }

    pub(crate) fn forget(&self, device: &str) {
        self.lock().devices.remove(device_uuid(device));
    }

    pub(crate) fn clear(&self) {
        self.lock().devices.clear();
    }

    pub(super) fn claim(&self, device: &str, ticket: &Ticket, busy: bool) -> Claim {
        self.lock().claim(device, ticket, busy, Instant::now())
    }

    pub(crate) fn finished(&self, device: &str, id: &str) {
        if let Some(list) = self.lock().devices.get_mut(device_uuid(device)) {
            list.retain_mut(|s| {
                if s.ticket.id != id {
                    return true;
                }
                if matches!(s.ticket.kind, Kind::Coop(_)) {
                    s.state = State::Ended(Instant::now());
                    true
                } else {
                    false
                }
            });
        }
    }
}

/// A failed launch leaves the previous entry untouched.
pub(crate) struct Opening {
    pub(crate) quit: Arc<AtomicBool>,
    starts: Arc<Starts>,
    device: String,
    seq: u64,
}

impl Opening {
    pub(crate) fn cancelled(&self) -> bool {
        let book = self.starts.lock();
        !book
            .devices
            .get(device_uuid(&self.device))
            .is_some_and(|list| {
                list.iter().any(|s| {
                    s.ticket.seq == self.seq
                        && !matches!(&s.state, State::Opening(Some(signal), _) if signal.requested())
                })
            })
    }

    pub(crate) fn identify(&self, id: &str) {
        if let Some(list) = self
            .starts
            .lock()
            .devices
            .get_mut(device_uuid(&self.device))
            && let Some(start) = list.iter_mut().find(|s| s.ticket.seq == self.seq)
        {
            start.ticket.id = id.to_owned();
        }
    }

    pub(crate) fn complete(
        &self,
        h: &crate::state::Shared,
        launch: &crate::state::Launch,
        generation: Option<&str>,
    ) -> bool {
        if launch.role != butterpollo_session::session::Role::Stream
            || launch.guest().is_some()
            || launch.is_guest_room()
        {
            return !self.cancelled();
        }
        if launch.isolated {
            return self.publish(Kind::Isolated, &launch.id);
        }
        if let Some(seat) = launch.nucleus {
            let kind = if launch.background == Some(true) {
                Kind::Background(seat.session)
            } else {
                Kind::Coop(seat.session)
            };
            return self.publish(kind, &launch.id);
        }
        if launch
            .client
            .uuid
            .ends_with(butterpollo_session::state::SECOND_SCREEN_SUFFIX)
        {
            return self.stream(Kind::Screen, &launch.id, &launch.preparing);
        }
        if let Some(generation) = generation {
            return self.publish(Kind::Desktop, generation);
        }
        let current = h.current_app.lock().unwrap();
        if let Some(app) = current
            .as_ref()
            .filter(|app| crate::device_access::same_device(&app.owner, &self.device))
        {
            return self.publish(Kind::Desktop, &app.generation);
        }
        !self.cancelled()
    }

    pub(crate) fn stream(&self, kind: Kind, id: &str, life: &Arc<AtomicBool>) -> bool {
        let mut book = self.starts.lock();
        if !book.publish(&self.device, self.seq, kind, id) {
            return false;
        }
        if let Some(start) = book
            .devices
            .get_mut(device_uuid(&self.device))
            .and_then(|list| list.iter_mut().find(|s| s.ticket.seq == self.seq))
        {
            start.stream = Some(Arc::downgrade(life));
        }
        true
    }

    pub(crate) fn publish(&self, kind: Kind, id: &str) -> bool {
        self.starts.lock().publish(&self.device, self.seq, kind, id)
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(list) = self
            .starts
            .lock()
            .devices
            .get_mut(device_uuid(&self.device))
        {
            list.retain(|s| s.ticket.seq != self.seq || !matches!(s.state, State::Opening(..)));
        }
    }
}

#[cfg(test)]
mod tests;
