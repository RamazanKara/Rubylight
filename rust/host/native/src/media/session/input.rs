//! Per-attachment inbox, drained by the shared input worker. No request,
//! sender or picture lock is held by the socket hook while it queues input.
use super::{
    Active, Link,
    translate::{Apply, Devices, Target},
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
use rubylight_wire::{input::Input, native_budget::Class};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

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

impl Link {
    pub(in crate::media) fn heard(&self, now: u64) {
        self.inbox.last.store(now, Ordering::Release);
    }
    pub(in crate::media) fn wake_input(&self) {
        if let Some(host) = self.host.upgrade()
            && let Some(m) = &host.pipeline
        {
            m.input_ready();
        }
    }
    pub(in crate::media) fn enqueue(&self, epoch: u16, part: InputPart<'_>) {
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
        let mut packet = Packet {
            at: Instant::now(),
            epoch,
            number: part.number,
            len: part.body.len(),
            bytes: [0; dg::FIRST_DATAGRAM],
        };
        packet.bytes[..packet.len].copy_from_slice(part.body);
        packets.push_back(packet);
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
        loop {
            let item = stream.read_record(&mut bytes).await?;
            if !text
                && let Some(state) = State::decode(item)
                && self.desktop_record(state).await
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
        self.desk.submit(event, self.link.rights())
    }
    fn release(&mut self) {
        self.desk.release();
    }
    fn lost(&mut self, lease: u16) {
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
    ack: Vec<u8>,
    motors: super::motors::Motors,
}

impl Receiver {
    fn release(&mut self, desk: &mut InputDesk<'_>, revoke: bool, link: Option<&Link>) {
        if revoke
            && let Some(lease) = self.log.unfocus()
            && let Some(link) = link
        {
            link.notify(Urgent::FocusLost { lease });
        }
        if self.released {
            return;
        }
        if let Some(link) = link {
            self.motors.follow(link, &[None; 16], Instant::now());
        }
        desk.release();
        let dropped = self.devices.dropped;
        self.devices = Devices::default();
        self.devices.dropped = dropped;
        self.log.release();
        self.released = true;
    }
    fn confirm(&mut self, link: &Link) {
        let (input_round, input_applied) = self.log.applied();
        if input_round == 0 {
            return;
        }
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
            let _ = link.output.send(Class::Feedback, 0, 0, out);
        }
    }
}

impl Active {
    pub(super) fn poll_input(&self, desk: &mut InputDesk<'_>) {
        let mut receiver = self.devices.lock().unwrap();
        let receiver = &mut *receiver;
        let state = self.state.lock().unwrap();
        let Some(link) = state.link.upgrade().filter(|l| l.live() && !state.ending) else {
            receiver.release(desk, false, None);
            return;
        };
        let Some(picture) = state.answer.tracks.pictures.first() else {
            return;
        };
        let inbox = &link.inbox;
        let changed = receiver.attachment != state.answer.attachment.id;
        let rights = link.rights();
        let away = self
            .host
            .upgrade()
            .is_none_or(|h| h.h.moves.owner_revision() != state.answer.attachment.owner_revision);
        let blocked = rights == 0 || away || self.screen.get().is_some_and(|s| s.locked());
        let silent = link
            .output
            .now()
            .saturating_sub(inbox.last.load(Ordering::Acquire))
            >= 1_000_000;
        let revoked = blocked || receiver.rights & !rights != 0;
        receiver.rights = rights;
        receiver.attachment = state.answer.attachment.id;
        if changed || revoked || silent {
            let had_input = !receiver.released;
            receiver.release(desk, revoked, Some(&link));
            if had_input {
                receiver.confirm(&link);
            }
        }
        if blocked || silent {
            inbox.packets.lock().unwrap().clear();
            link.desktop.clear();
            desk.clipboard(0, None, |_| {});
            return;
        }
        let mut apply = Apply {
            target: Inject { desk, link: &link },
            surface: picture.surface,
            transform: picture.transform,
            devices: &mut receiver.devices,
        };
        let mut received = None;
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
                Ok(Some(_)) => {
                    receiver.released = false;
                }
                Ok(None) => apply.devices.dropped += 1,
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
                    apply.target.submit(Input::Battery {
                        id: controller,
                        state,
                        percent,
                    });
                } else {
                    apply.devices.dropped += 1;
                }
            }
            next.take();
            slot.taken.notify_one();
        }
        let rights = link.rights();
        if receiver.rights & !rights != 0 || !link.live() {
            receiver.release(desk, true, Some(&link));
        } else {
            desk.finish(received, rights);
            self.desktop(&link, desk, rights, picture.track);
            if link.hello.kinds.contains(&kind::HAPTICS) {
                receiver
                    .motors
                    .follow(&link, &receiver.devices.pads, Instant::now());
                desk.feedback(|kind, data| receiver.motors.report(&link, kind, data));
            }
        }
        drop(state);
        if received.is_some() {
            receiver.confirm(&link);
        }
    }
}
