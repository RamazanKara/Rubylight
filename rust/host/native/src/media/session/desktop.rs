//! STATE carries only the cursor descriptor, its place or a clipboard
//! offer. FETCH bodies are delivered independently of input and urgent.
use super::{Active, Link};
use butterpollo_stream::stream::{self, native::InputDesk};
use rubylight_native::{
    Answer, Request,
    fetch::{self, Offers},
    wire::{
        record::{Cursor, Message, State},
        stream::fetch as body,
    },
};
use rubylight_protocol::{
    clipboard_sync::{CLIPBOARD_SYNC_MESSAGE_TYPE as CLIP, Frame},
    cursor_shape::{
        CURSOR_POSITION_MESSAGE_TYPE as POSITION, CURSOR_SHAPE_MESSAGE_TYPE as SHAPE,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE as REQUEST, CursorShape, CursorShapeRequest,
    },
    guests_changed::GUESTS_CHANGED_MESSAGE_TYPE as GUESTS_CHANGED,
    launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE as LAUNCH_CURTAIN,
    running_game::RUNNING_GAME_MESSAGE_TYPE as RUNNING_GAME,
};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Default)]
pub(in crate::media) struct Desktop {
    offers: Offers,
    changes: Mutex<VecDeque<(u16, Vec<u8>)>>,
    changed: tokio::sync::Notify,
    cursor: Mutex<Option<Vec<u8>>>,
    hello: Mutex<Option<Vec<u8>>>,
    copies: Mutex<VecDeque<Vec<u8>>>,
}
impl Desktop {
    #[cfg(test)]
    pub(in crate::media) fn setup_pending(&self) -> bool {
        self.hello.lock().unwrap().is_some() && self.cursor.lock().unwrap().is_some()
    }
    fn publish(&self, kind: u16, state: State<'_>) -> bool {
        let mut bytes = Vec::new();
        if !state.encode_into(&mut bytes) {
            return false;
        }
        let mut queue = self.changes.lock().unwrap();
        if matches!(
            kind,
            POSITION | LAUNCH_CURTAIN | RUNNING_GAME | GUESTS_CHANGED
        ) {
            queue.retain(|(k, _)| *k != kind);
        }
        if queue.len() >= 16 {
            return false;
        }
        queue.push_back((kind, bytes));
        self.changed.notify_one();
        true
    }
    fn cursor(&self, track: u16, epoch: u16, id: u16, payload: &[u8]) -> bool {
        let raw = State::Message(Message {
            action: false,
            scope: track,
            epoch,
            id,
            payload,
        });
        if id == POSITION {
            return self.publish(id, raw);
        }
        let (cursor, id) = match CursorShape::decode(payload) {
            Some(CursorShape::Hide) => (Cursor::Hidden, 0),
            Some(CursorShape::Default) => (Cursor::Default, 0),
            Some(CursorShape::Show { .. }) => {
                self.offers.forget_cursor();
                return self.publish(SHAPE, raw);
            }
            Some(CursorShape::Image { id, .. }) => {
                self.offers.cursor(id, payload);
                (Cursor::Image, id)
            }
            None => return false,
        };
        if cursor != Cursor::Image {
            self.offers.forget_cursor();
        }
        self.publish(SHAPE, State::CursorShape { track, cursor, id })
    }
    pub(super) fn clear(&self) {
        self.changes
            .lock()
            .unwrap()
            .retain(|(k, _)| matches!(*k, LAUNCH_CURTAIN | RUNNING_GAME | GUESTS_CHANGED));
        self.offers.clear();
        self.copies.lock().unwrap().clear();
        // Keep only setup preferences and non-private session state through
        // startup, silence and lock. Clipboard bodies and offers must never
        // survive a pause.
    }
}

impl Link {
    fn access(&self, kind: u16, writing: bool) -> bool {
        let Some(host) = self.host.upgrade() else {
            return false;
        };
        let Some(active) = self.current() else {
            return false;
        };
        let Some(s) = active.session() else {
            return false;
        };
        let state = active.state.lock().unwrap();
        let private_desktop = !matches!(kind, LAUNCH_CURTAIN | RUNNING_GAME | GUESTS_CHANGED);
        if state.ending
            || !state.on(self)
            || !self.live()
            || s.stopping()
            || state.answer.tracks.pictures.is_empty()
            || host.h.moves.owner_revision() != state.answer.attachment.owner_revision
            || (private_desktop && active.screen.get().is_none_or(|screen| screen.private()))
            || (kind == RUNNING_GAME && active.screen.get().is_some_and(|screen| screen.away()))
        {
            return false;
        }
        drop(state);
        let rights = self.rights();
        if rights == 0 {
            return false;
        }
        let Ok(cfg) = stream::effective_config(&host.h, &s.launch) else {
            return false;
        };
        if kind == LAUNCH_CURTAIN {
            return butterpollo_stream::extensions::launch_curtain_stream(&cfg, &s.launch);
        }
        if kind == RUNNING_GAME {
            return butterpollo_stream::extensions::running_game_stream(&cfg, &s.launch);
        }
        if kind == GUESTS_CHANGED {
            return butterpollo_stream::extensions::guests_changed_stream(&s.launch);
        }
        if kind == POSITION {
            return butterpollo_stream::extensions::cursor_shape_for_launch(
                &host.h, &cfg, &s.launch,
            ) || butterpollo_stream::extensions::cursor_position(&cfg);
        }
        if matches!(kind, body::CURSOR | SHAPE) {
            return butterpollo_stream::extensions::cursor_shape_for_launch(
                &host.h, &cfg, &s.launch,
            );
        }
        if !s.launch.options.extensions.clipboard_sync
            || s.launch.guest().is_some()
            || !host.h.device_guests.full_access(&s)
        {
            return false;
        }
        let allowed = stream::clipboard_sync::allowed(&cfg, &s.launch).live(rights);
        if kind == CLIP {
            return allowed.any();
        }
        (if writing { allowed.write } else { allowed.read })
            && (kind == body::TEXT || kind == body::IMAGE && allowed.png.is_some())
    }
    pub(crate) fn fetch(&self, req: &Request) -> Answer {
        self.desktop
            .offers
            .answer(req, |kind| self.access(kind, false))
    }
    pub(crate) async fn next_desktop(&self) -> Vec<u8> {
        loop {
            let next = self.desktop.changes.lock().unwrap().pop_front();
            if let Some((kind, bytes)) = next {
                if self.access(kind, false) {
                    return bytes;
                }
            } else {
                self.desktop.changed.notified().await
            }
        }
    }
    pub(super) fn desktop_record(&self, record: State<'_>, pending: &mut fetch::Pending) -> bool {
        match record {
            State::Message(m) if m.id == REQUEST => {
                let Some(active) = self.current() else {
                    return true;
                };
                let state = active.state.lock().unwrap();
                if state.on(self)
                    && state
                        .answer
                        .tracks
                        .pictures
                        .first()
                        .is_some_and(|p| (m.scope, m.epoch) == (p.track.id, p.track.epoch))
                    && CursorShapeRequest::decode(m.payload).is_some()
                {
                    *self.desktop.cursor.lock().unwrap() = Some(m.payload.to_vec());
                    self.wake_input();
                }
                true
            }
            State::Message(m)
                if m.id == CLIP
                    && m.scope == 0
                    && m.epoch == 0
                    && Frame::decode(m.payload).is_some_and(|frame| frame.is_hello()) =>
            {
                *self.desktop.hello.lock().unwrap() = Some(m.payload.to_vec());
                self.wake_input();
                true
            }
            State::ClipboardOffer {
                revision,
                formats,
                size,
            } => {
                let Some(key) = fetch::item(formats, revision) else {
                    return true;
                };
                if !self.access(key.kind, true) {
                    return true;
                }
                pending.start(&self.connection, key, Some(size));
                true
            }
            _ => false,
        }
    }
    pub(super) fn fetched(&self, key: rubylight_native::wire::route::Fetch, bytes: Vec<u8>) {
        if self.access(key.kind, true) && fetch::clipboard(key, &bytes).is_some() {
            self.copy(bytes);
        }
    }
    fn copy(&self, bytes: Vec<u8>) {
        let mut queue = self.desktop.copies.lock().unwrap();
        if queue.len() < 4 {
            queue.push_back(bytes);
            self.wake_input();
        }
    }
}

impl Active {
    pub(super) fn session_state(&self, link: &Link, desk: &mut InputDesk<'_>, away: bool) {
        desk.launch_curtain(|payload| {
            link.desktop.publish(
                LAUNCH_CURTAIN,
                State::Message(Message {
                    action: false,
                    scope: 0,
                    epoch: 0,
                    id: LAUNCH_CURTAIN,
                    payload,
                }),
            )
        });
        if !away {
            desk.running_game(|payload| {
                link.desktop.publish(
                    RUNNING_GAME,
                    State::Message(Message {
                        action: false,
                        scope: 0,
                        epoch: 0,
                        id: RUNNING_GAME,
                        payload,
                    }),
                )
            });
        }
        desk.guests_changed(|payload| {
            link.desktop.publish(
                GUESTS_CHANGED,
                State::Message(Message {
                    action: false,
                    scope: 0,
                    epoch: 0,
                    id: GUESTS_CHANGED,
                    payload,
                }),
            )
        });
    }
    pub(super) fn desktop(
        &self,
        link: &Link,
        desk: &mut InputDesk<'_>,
        rights: u32,
        track: rubylight_native_api::stream::Track,
    ) {
        let desktop = &link.desktop;
        let request = desktop.cursor.lock().unwrap().take();
        desk.cursor(request.as_deref(), |id, bytes| {
            desktop.cursor(track.id, track.epoch, id, bytes)
        });
        let copy = desktop
            .hello
            .lock()
            .unwrap()
            .take()
            .or_else(|| desktop.copies.lock().unwrap().pop_front());
        desk.clipboard(rights, copy.as_deref(), |packet| {
            if let Some(frame) = Frame::decode(&packet)
                && let Some(
                    state @ State::ClipboardOffer {
                        formats, revision, ..
                    },
                ) = desktop.offers.clipboard(&frame)
                && let Some(key) = fetch::item(formats, revision)
            {
                desktop.publish(key.kind, state);
            }
        });
    }
}
