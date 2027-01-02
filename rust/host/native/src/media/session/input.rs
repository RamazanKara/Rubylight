//! Per-attachment inbox, drained by the shared input worker. No request,
//! sender or picture lock is held by the socket hook while it queues input.
use super::{
    Active, Link,
    translate::{Apply, Devices, PadState, Target},
};
use butterpollo_stream::stream::native::InputDesk;
use rubylight_native::{
    Stream,
    wire::{
        datagram::{self as dg, PartHead, kind},
        feedback::Feedback,
        input::{Event, InputPart, InputReceiver, LongRead, What},
        record::{self, Long, State, Urgent},
        stream::{self, close},
    },
};
use rubylight_native_api::stream::{Answer, Attachment, PictureTrack};
use rubylight_protocol::input_repeat::Confirm;
use rubylight_wire::{input::Input, native_budget::Class};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

// PLAN can change the bitrate but never the surface. Publish the binding
// once per attachment so input never takes the picture/PLAN state lock.
#[derive(Clone)]
pub(super) struct Route {
    pub(super) link: Weak<Link>,
    pub(super) attachment: Attachment,
    picture: Option<PictureTrack>,
}
impl Route {
    pub fn new(link: &Arc<Link>, answer: &Answer) -> Self {
        Self {
            link: Arc::downgrade(link),
            attachment: answer.attachment,
            picture: answer.tracks.pictures.first().copied(),
        }
    }
}

const LIMIT: usize = 32;
const MAX_AGE: Duration = Duration::from_millis(32);

struct Packet {
    at: Instant,
    epoch: u16,
    number: u32,
    len: usize,
    bytes: [u8; dg::FIRST_DATAGRAM],
}

#[derive(Default)]
struct Streamed {
    open: AtomicBool,
    next: Mutex<Option<(u16, Vec<u8>)>>,
    taken: tokio::sync::Notify,
}

pub(in crate::media) struct Inbox {
    packets: Mutex<VecDeque<Packet>>,
    last: AtomicU64,
    text: Streamed,
    state: Streamed,
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            packets: Mutex::new(VecDeque::with_capacity(LIMIT)),
            last: Default::default(),
            text: Default::default(),
            state: Default::default(),
        }
    }
}

impl Inbox {
    fn discard(&self) {
        self.packets.lock().unwrap().clear();
        for slot in [&self.text, &self.state] {
            if slot.next.lock().unwrap().take().is_some() {
                slot.taken.notify_one();
            }
        }
    }
}

impl Link {
    pub(in crate::media) fn heard(&self, now: u64) {
        // The control worker may drain an earlier packet after a fresh key.
        self.inbox.last.fetch_max(now, Ordering::Release);
    }
    pub(in crate::media) fn wake_input(&self) {
        if let Some(host) = self.host.upgrade()
            && let Some(m) = &host.pipeline
        {
            m.input_ready();
        }
    }
    pub(in crate::media) fn enqueue(&self, at: Instant, epoch: u16, part: InputPart<'_>) {
        if self.hello.role != rubylight_native::wire::hello::role::PLAY
            || self.current().is_none()
            || part.body.len() > dg::FIRST_DATAGRAM
        {
            return;
        }
        let mut packets = self.inbox.packets.lock().unwrap();
        if packets.len() >= LIMIT {
            return;
        }
        // Fill the inbox slot directly from Quinn's decrypted slice.
        packets.push_back(Packet {
            at,
            epoch,
            number: part.number,
            len: part.body.len(),
            bytes: [0; dg::FIRST_DATAGRAM],
        });
        packets.back_mut().unwrap().bytes[..part.body.len()].copy_from_slice(part.body);
        if packets.len() == 1 {
            drop(packets);
            self.wake_input();
        }
    }

    pub(crate) async fn input_records(&self, mut stream: Stream) -> anyhow::Result<()> {
        let text = stream.kind() == stream::TEXT;
        let slot = if text {
            &self.inbox.text
        } else {
            &self.inbox.state
        };
        if self.hello.role != rubylight_native::wire::hello::role::PLAY
            || self.current().is_none()
            || slot.open.swap(true, Ordering::AcqRel)
        {
            stream.reset(close::NOT_ALLOWED);
            return Ok(());
        }
        let mut bytes = Vec::new();
        let mut pending = rubylight_native::fetch::Pending::default();
        loop {
            let item = pending
                .read(&mut stream, &mut bytes, |key, bytes| {
                    self.fetched(key, bytes)
                })
                .await?;
            if !text
                && let Some(state) = State::decode(item)
                && self.desktop_record(state, &mut pending)
            {
                continue;
            }
            let allowed = if text {
                Long::decode(item).is_some_and(|l| {
                    Event::decode(l.event).is_some_and(|event| {
                        event.belongs_to(l.device)
                            && matches!(event.what, What::Text(_) | What::Attributes(_))
                    })
                })
            } else {
                matches!(State::decode(item), Some(State::Battery { .. }))
            };
            if !allowed {
                if item.kind & record::ACTION != 0 || text {
                    stream.reset(close::FORMAT);
                    return Ok(());
                }
                continue;
            }
            *slot.next.lock().unwrap() = Some((item.kind, std::mem::take(&mut bytes)));
            self.wake_input();
            if tokio::time::timeout(Duration::from_secs(1), slot.taken.notified())
                .await
                .is_err()
            {
                slot.next.lock().unwrap().take();
                self.connection.close(close::INPUT_STALLED);
                return Ok(());
            }
        }
    }
    #[cfg(test)]
    pub(in crate::media) fn silence(&self) {
        self.inbox.last.store(
            self.output.now().saturating_sub(1_200_000),
            Ordering::Release,
        );
    }
    pub(super) fn rights(&self) -> u32 {
        let Some(host) = self.host.upgrade() else {
            return 0;
        };
        let Ok(paired) = host.h.paired.read() else {
            return 0;
        };
        paired
            .client_by_certificate(&self.certificate)
            .filter(|c| {
                c.uuid == self.device
                    && c.perm & butterpollo_stream::device_access::VIEW != 0
                    && !butterpollo_stream::invites::invited_expired(c)
            })
            .map_or(0, |c| c.perm)
    }
}

struct Inject<'a, 'b> {
    desk: &'a mut InputDesk<'b>,
    link: &'a Link,
}
impl Target for Inject<'_, '_> {
    fn submit(&mut self, event: Input) -> bool {
        self.desk.submit(
            event,
            self.link.rights(),
            self.link.hello.kinds.contains(&kind::HAPTICS),
        )
    }
    fn release(&mut self) {
        self.desk.release();
    }
    fn lost(&mut self, lease: u16) {
        self.desk.release_focus();
        self.link.notify(Urgent::FocusLost { lease });
    }
}

#[derive(Default)]
pub(super) struct Receiver {
    log: InputReceiver,
    devices: Devices,
    attachment: u32,
    rights: u32,
    released: bool,
    locked: bool,
    lock_epoch: u64,
    ack: Vec<u8>,
    last_confirm: Option<Instant>,
    owed: bool,
    motors: super::motors::Motors,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Focus {
    lease: Option<(u16, u16)>,
    pads: [PadState; 16],
    rights: u32,
    lock_epoch: u64,
}

impl Focus {
    pub(super) fn lock_epoch(&self) -> u64 {
        self.lock_epoch
    }
    pub(super) fn revoke(&mut self) {
        self.lease = None;
        for pad in &mut self.pads {
            pad.suspend();
        }
    }
    #[cfg(test)]
    pub(super) fn for_test(lease: Option<(u16, u16)>, rights: u32, lock_epoch: u64) -> Self {
        Self {
            lease,
            pads: Default::default(),
            rights,
            lock_epoch,
        }
    }
    #[cfg(test)]
    pub(super) fn lease(&self) -> Option<(u16, u16)> {
        self.lease
    }
}

impl Receiver {
    pub(super) fn focus(&self) -> Focus {
        Focus {
            lease: self.log.resumable_focus(),
            pads: self.devices.previous(),
            rights: self.rights,
            lock_epoch: self.lock_epoch,
        }
    }
    pub(super) fn returning(focus: Focus, lock_epoch: u64) -> Self {
        Self {
            log: InputReceiver::returning(focus.lease),
            devices: Devices::returning(focus.pads),
            // The first pass must revoke even the saved lease on a loss
            // of rights. Desk::submit still checks every individual event.
            rights: focus.rights,
            lock_epoch,
            ..Default::default()
        }
    }
    fn release(&mut self, desk: &mut InputDesk<'_>, revoke: bool, link: Option<&Link>) {
        if revoke
            && let Some(lease) = self.log.unfocus()
            && let Some(link) = link
        {
            link.notify(Urgent::FocusLost { lease });
        }
        if self.released {
            if revoke {
                self.devices.release(true);
            }
            return;
        }
        if let Some(link) = link {
            self.motors.follow(link, &[None; 16], Instant::now());
        }
        desk.release();
        self.devices.release(revoke);
        self.log.release();
        self.released = true;
    }
    fn confirm(&mut self, link: &Link) {
        let (input_round, input_applied) = self.log.applied();
        if input_round == 0 {
            return;
        }
        self.owed = false;
        self.last_confirm = Some(Instant::now());
        let out = &mut self.ack;
        out.clear();
        out.resize(dg::HEADER_BYTES, 0);
        out.extend_from_slice(
            &PartHead {
                kind: kind::FEEDBACK,
                ..Default::default()
            }
            .encode(),
        );
        let feedback = Feedback {
            input_round,
            input_applied,
            stride: 1,
            ..Default::default()
        };
        if feedback.encode_into(out) {
            out.resize(out.len() + dg::TAG_BYTES, 0);
            let _ = link.enqueue_control(Class::Feedback, out);
        }
    }
}

impl Active {
    #[cfg(test)]
    pub(in crate::media) fn change_input_owner(&self) {
        self.input_route.lock().unwrap().attachment.owner_revision ^= 1;
    }

    pub(super) fn silence_pads(&self) {
        let mut receiver = self.devices.lock().unwrap();
        let route = self.input_route.lock().unwrap();
        if let Some(link) = route.link.upgrade().filter(|l| l.live()) {
            receiver.motors.follow(&link, &[None; 16], Instant::now());
        }
    }
    pub(super) fn poll_input(&self, desk: &mut InputDesk<'_>) {
        // Lock order is `Book.sessions` -> `active.state` -> `active.devices`
        // (`Book::expire`). Release `self.devices` before `poll_access_notice`
        // locks `self.state` so expiration and input polling never AB-BA deadlock.
        if let Some(link) = self.poll_input_locked(desk) {
            let _ = self.poll_access_notice(&link, false);
        }
    }

    fn poll_input_locked(&self, desk: &mut InputDesk<'_>) -> Option<Arc<Link>> {
        let mut receiver = self.devices.lock().unwrap();
        let receiver = &mut *receiver;
        let route = self.input_route.lock().unwrap().clone();
        // Wait for the screen watch to deliver its first real lock state.
        // Block injection and private desktop data without wiping a saved lease.
        let Some(screen) = self.screen.get().filter(|s| !s.starting()) else {
            if let Some(link) = route.link.upgrade().filter(|l| l.live()) {
                link.desktop.clear();
            }
            desk.pause_clipboard();
            return None;
        };
        let epoch = screen.observe();
        let locked = screen.locked();
        let away = screen.away();
        let epoch_changed = epoch != receiver.lock_epoch;
        receiver.lock_epoch = epoch;
        let screen_blocked = locked || away;

        let Some(link) = route.link.upgrade().filter(|l| l.live()) else {
            let revoke = epoch_changed || (screen_blocked && !receiver.locked);
            receiver.locked = screen_blocked;
            receiver.release(desk, revoke, None);
            return None;
        };
        let Some(picture) = route.picture else {
            return None;
        };
        let inbox = &link.inbox;
        let changed = receiver.attachment != route.attachment.id;
        let rights = link.rights();
        let blocked_now = || {
            self.host
                .upgrade()
                .is_none_or(|h| h.h.moves.owner_revision() != route.attachment.owner_revision)
                || !link.live()
        };
        let blocked = rights == 0 || blocked_now();
        let silent = link
            .output
            .now()
            .saturating_sub(inbox.last.load(Ordering::Acquire))
            >= 1_000_000;
        // GameStream follows the Windows sign-in desktop. Let go of old
        // presses on lock or user switch, then admit fresh input only when
        // this user holds the console.
        let locking = epoch_changed || (screen_blocked && (changed || !receiver.locked));
        receiver.locked = screen_blocked;
        let revoked = blocked || receiver.rights & !rights != 0 || locking;
        receiver.rights = rights;
        receiver.attachment = route.attachment.id;
        if changed || revoked || silent {
            let had_input = !receiver.released;
            receiver.release(desk, revoked, Some(&link));
            if had_input {
                receiver.confirm(&link);
            }
        }
        let desktop_due = desk.desktop_due();
        let poll_access = if desktop_due && !blocked {
            self.session_state(&link, desk, away);
            Some(link.clone())
        } else {
            None
        };
        let private = blocked || silent || screen_blocked || desktop_due && screen.private();
        if private {
            link.desktop.clear();
            desk.pause_clipboard();
        }
        // A new attachment has no old packets to discard. A deliberate
        // new press may still reach this user's sign-in desktop, never
        // another user's session.
        if blocked || silent || away || locking && !changed {
            inbox.discard();
            return poll_access;
        }
        let mut apply = Apply {
            target: Inject { desk, link: &link },
            surface: picture.surface,
            transform: picture.transform,
            devices: &mut receiver.devices,
        };
        let mut received = None;
        let mut confirm = Confirm::No;
        for _ in 0..LIMIT {
            let Some(p) = inbox.packets.lock().unwrap().pop_front() else {
                break;
            };
            if p.at.elapsed() > MAX_AGE {
                continue;
            }
            let part = InputPart {
                body: &p.bytes[..p.len],
                number: p.number,
            };
            match receiver.log.part(p.epoch, &part, &mut apply) {
                Ok(Some(when)) => {
                    receiver.released = false;
                    confirm = confirm.max(when);
                }
                Ok(None) => {
                    apply.devices.dropped += 1;
                    confirm = Confirm::Now;
                }
                Err(_) => continue,
            }
            received.get_or_insert(p.at);
        }
        for slot in [&inbox.text, &inbox.state] {
            let mut next = slot.next.lock().unwrap();
            let Some((kind, bytes)) = next.as_ref() else {
                continue;
            };
            let item = record::Record {
                kind: *kind,
                body: bytes,
            };
            if let Some(long) = Long::decode(item) {
                if receiver.log.long(&long, &mut apply) == LongRead::Early {
                    continue;
                }
                receiver.released = false;
            } else if let Some(State::Battery {
                controller,
                generation,
                state,
                percent,
            }) = State::decode(item)
            {
                if apply.devices.pads[controller as usize] == Some(generation) {
                    if !apply.target.submit(Input::Battery {
                        id: controller,
                        state,
                        percent,
                    }) {
                        apply.devices.dropped += 1;
                    }
                } else {
                    apply.devices.dropped += 1;
                }
            }
            next.take();
            slot.taken.notify_one();
        }
        let applied = desk.finish(received, || {
            let current = link.rights();
            (rights & !current == 0 && !blocked_now()).then_some(current)
        });
        if !applied {
            receiver.release(desk, true, Some(&link));
            receiver.confirm(&link);
        } else {
            // As on the shared control worker, transitions are confirmed
            // immediately. Bundle motion on its existing 8 ms feedback turn.
            receiver.owed |= confirm == Confirm::Soon;
            if confirm == Confirm::Now
                || receiver.owed
                    && receiver
                        .last_confirm
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(8))
            {
                receiver.confirm(&link);
            }
            if desktop_due
                && !private
                && let Ok(state) = self.state.try_lock()
                && state.on(&link)
                && let Some(p) = state.answer.tracks.pictures.first()
            {
                let track = p.track;
                drop(state);
                self.desktop(&link, desk, rights, track);
            }
            if link.hello.kinds.contains(&kind::HAPTICS) {
                receiver
                    .motors
                    .follow(&link, &receiver.devices.pads, Instant::now());
                desk.feedback(|kind, data| receiver.motors.report(&link, kind, data));
            }
        }
        poll_access
    }
}
