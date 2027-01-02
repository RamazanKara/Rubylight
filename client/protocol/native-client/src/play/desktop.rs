//! STATE carries cursor changes and clipboard offers. A request to
//! fetch a body has its own stream, separate from urgent and text.
use super::*;
use nightjar_engine::control::{
    ClientMessage, ControlEvent as Event, CursorShape as Shape, SendError,
    model::CURSOR_SHAPE_REQUEST_MAX_EDGE,
};
use rubylight_native::{
    fetch,
    wire::{
        record::{Cursor, Message, State},
        route::Fetch,
        stream::{self, fetch as body},
    },
};
use rubylight_protocol::{
    clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE as CLIP,
    cursor_shape::{
        CURSOR_POSITION_MESSAGE_TYPE as POSITION, CURSOR_SHAPE_MESSAGE_TYPE as SHAPE,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE as REQUEST, CursorPosition, CursorShape,
        CursorShapeRequest, CursorState,
    },
    guests_changed::{self, GUESTS_CHANGED_MESSAGE_TYPE as GUESTS_CHANGED},
    launch_curtain::{CurtainState, LAUNCH_CURTAIN_STATE_MESSAGE_TYPE as LAUNCH_CURTAIN},
    running_game::{self, RUNNING_GAME_MESSAGE_TYPE as RUNNING_GAME},
};

impl Play {
    pub fn desktop(&self, command: ClientMessage) -> Result<(), SendError> {
        let active = self.live.current();
        let inputs = active
            .sockets
            .inputs
            .as_ref()
            .ok_or(SendError::Unsupported)?;
        let mut bytes = Vec::new();
        let payload;
        let state = match command {
            ClientMessage::CursorShapeRequest {
                enabled,
                want_position,
                want_state,
            } => {
                let Some(track) = active.answer.tracks.pictures.first() else {
                    return Err(SendError::Unsupported);
                };
                payload = CursorShapeRequest {
                    enabled,
                    want_position,
                    want_state,
                    max_edge: CURSOR_SHAPE_REQUEST_MAX_EDGE,
                }
                .encode_bytes();
                State::Message(Message {
                    action: true,
                    scope: track.track.id,
                    epoch: active.video_epoch.load(Ordering::Acquire),
                    id: REQUEST,
                    payload: &payload,
                })
            }
            ClientMessage::ClipboardSync(frame) if self.live.clipboard => {
                if frame.is_hello() {
                    payload = frame.encode().ok_or(SendError::Invalid)?;
                    State::Message(Message {
                        action: false,
                        scope: 0,
                        epoch: 0,
                        id: CLIP,
                        payload: &payload,
                    })
                } else {
                    inputs.offers.clipboard(&frame).ok_or(SendError::Invalid)?
                }
            }
            _ => return Err(SendError::Unsupported),
        };
        if !state.encode_into(&mut bytes) {
            return Err(SendError::Invalid);
        }
        inputs
            .state
            .try_send((std::time::Instant::now(), bytes))
            .map_err(|_| SendError::Stopped)
    }
}
fn fetched(live: &Live, key: Fetch, bytes: Vec<u8>) {
    let Some(shared) = live
        .listener()
        .filter(|s| !s.stopping.load(Ordering::Acquire))
    else {
        return;
    };
    let event = if key.kind == body::CURSOR {
        let Some(CursorShape::Image { id, image }) = CursorShape::decode(&bytes) else {
            return;
        };
        if u64::from(id) != key.revision {
            return;
        }
        Event::CursorShape(Shape::Image {
            id,
            width: image.width,
            height: image.height,
            hotspot_x: image.hotspot_x,
            hotspot_y: image.hotspot_y,
            scale_percent: image.scale,
            original_width: image.original_width,
            original_height: image.original_height,
            rgba: image.pixels,
        })
    } else {
        let Some(frame) = fetch::clipboard(key, &bytes) else {
            return;
        };
        Event::ClipboardSync(frame)
    };
    shared.listener.control_event(event);
}
async fn read(
    live: &Live,
    mut stream: Stream,
    reject: tokio::sync::mpsc::Sender<u16>,
) -> io::Result<()> {
    let mut pending = fetch::Pending::default();
    let mut bytes = Vec::new();
    loop {
        let record = pending
            .read(&mut stream, &mut bytes, |key, bytes| {
                fetched(live, key, bytes)
            })
            .await?;
        if record.kind & record::ACTION != 0 {
            reject
                .try_send(record.kind)
                .map_err(|_| io::ErrorKind::InvalidData)?;
            continue;
        }
        let active = live.current();
        let Some(p) = active.answer.tracks.pictures.first() else {
            continue;
        };
        let Some(shared) = live.listener() else {
            continue;
        };
        let event = match State::decode(record) {
            Some(State::CursorShape { track, cursor, id }) if track == p.track.id => {
                pending.forget_cursor();
                let shape = match cursor {
                    Cursor::Default => Shape::Default,
                    Cursor::Hidden => Shape::Hide,
                    Cursor::Image => {
                        pending.start(
                            &active.connection,
                            Fetch {
                                kind: body::CURSOR,
                                revision: id.into(),
                            },
                            None,
                        );
                        continue;
                    }
                };
                Event::CursorShape(shape)
            }
            Some(State::Message(m))
                if !m.action
                    && m.scope == p.track.id
                    && m.epoch == active.video_epoch.load(Ordering::Acquire) =>
            {
                match m.id {
                    POSITION => {
                        if let Some(state) = CursorState::decode(m.payload) {
                            Event::CursorState(state)
                        } else if let Some(position) = CursorPosition::decode(m.payload) {
                            Event::CursorPosition(position)
                        } else {
                            continue;
                        }
                    }
                    SHAPE => {
                        if let Some(CursorShape::Show { id }) = CursorShape::decode(m.payload) {
                            pending.forget_cursor();
                            Event::CursorShape(Shape::Show { id })
                        } else {
                            continue;
                        }
                    }
                    _ => continue,
                }
            }
            Some(State::Message(m)) if !m.action && m.scope == 0 && m.epoch == 0 => match m.id {
                LAUNCH_CURTAIN if live.extensions.launch_curtain => {
                    let Some(state) = CurtainState::decode(m.payload) else {
                        continue;
                    };
                    Event::LaunchCurtain(state)
                }
                RUNNING_GAME if live.extensions.running_game => {
                    let Some(app) = running_game::decode(m.payload) else {
                        continue;
                    };
                    Event::RunningGame(app)
                }
                GUESTS_CHANGED if live.extensions.guests_changed => {
                    if !guests_changed::decode(m.payload) {
                        continue;
                    }
                    Event::GuestsChanged
                }
                _ => continue,
            },
            Some(State::ClipboardOffer {
                revision,
                formats,
                size,
            }) if live.clipboard => {
                let Some(key) = fetch::item(formats, revision) else {
                    continue;
                };
                pending.start(&active.connection, key, Some(size));
                continue;
            }
            _ => continue,
        };
        if !shared.stopping.load(Ordering::Acquire) {
            shared.listener.control_event(event)
        }
    }
}

pub(super) async fn serve(live: &Live, reject: tokio::sync::mpsc::Sender<u16>) -> io::Result<()> {
    let active = live.current();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut send = Some(tx);
    let incoming = async {
        loop {
            // Losing the connection ends Play. A reset during a single
            // stream header belongs to that stream alone.
            let Ok(mut s) = active.connection.incoming().await?.await else {
                continue;
            };
            match s.kind() {
                stream::STATE if send.is_some() => {
                    let _ = send.take().unwrap().send(s);
                }
                stream::REQUEST if active.sockets.inputs.is_some() => {
                    let inputs = active.sockets.inputs.as_ref().unwrap();
                    let reply = async {
                        let request = s
                            .read_request_if(|method| method == method::FETCH, |_, _| Ok(0))
                            .await?;
                        let answer = inputs
                            .offers
                            .answer(&request, |kind| live.clipboard && kind != body::CURSOR);
                        s.send_answer(method::FETCH, &answer).await
                    };
                    if !matches!(
                        tokio::time::timeout(std::time::Duration::from_secs(3), reply).await,
                        Ok(Ok(()))
                    ) {
                        s.reset(close::FORMAT);
                    }
                }
                _ => s.reset(close::NOT_ALLOWED),
            }
        }
    };
    let changes = async {
        read(
            live,
            rx.await.map_err(|_| io::ErrorKind::BrokenPipe)?,
            reject,
        )
        .await
    };
    tokio::select! {result=incoming=>result,result=changes=>result}
}
