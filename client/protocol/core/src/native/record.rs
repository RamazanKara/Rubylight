//! The records on the urgent, text, state and USB streams.
//!
//! A record is `type: u16`, `length: u16`, then that many bytes; on a USB stream the length is a
//! u32. [`next`] and [`next_usb`] take one off the front of what a stream brought and check the
//! stream's limit before they wait for its bytes. Fields, in their order:
//!
//! | Type | Record | Fields |
//! |---|---|---|
//! | 1, 2, 3 | hellos | [`super::hello`] |
//! | 4 | [`Urgent::Refused`] | type u16, reason u16 |
//! | 16 | [`Urgent::TrackReady`] | track u16, epoch u16, picture u32, format u8 |
//! | 17 | [`Urgent::TrackChanged`] | track u16, epoch u16, reason u16, format u8 |
//! | 18 | [`Urgent::TrackEnded`] | track u16, reason u16 |
//! | 19 | [`Urgent::FocusLost`] | lease u16 |
//! | 32 | [`State::CursorShape`] | track u16, shape u8, id u32 |
//! | 33 | [`State::ClipboardOffer`] | revision u64, formats u16, size u64 |
//! | 34 | [`State::Changed`] | resource u16, flags u8, revision u64, bytes u16, JSON |
//! | 35 | [`State::SubscriptionEnded`] | resource u16, reason u16 |
//! | 36 | [`State::Battery`] | controller u8, generation u16, state u8, percent u8 |
//! | 37 | [`State::Heartbeat`] | empty |
//! | 48 | [`Long`] | round u16, device u8, number u32, bytes u16, an event of [`super::input`] |
//! | 64 | [`Message`] | scope u16, epoch u16, id u16, bytes u16, payload |
//! | 80 | [`Usb::Data`] | bytes u32, a piece of the USB/IP stream |
//! | 0x8001 | [`Urgent::Cancel`] | operation u64 |
//! | 0x8002 | [`Urgent::Stop`] | what u8, id u32 |
//! | 0x8003 | [`Urgent::Revoke`] | what u8, id u32, reason u16 |
//! | 0x8004 | [`Urgent::MotorZero`] | controller u8, generation u16, counter u16 |
//! | 0x8005 | [`Urgent::TrackPause`] | track u16, paused u8 |
//! | 0x8040 | [`Message`] that is an action | as 64 |
//!
//! [`Message`] carries a control message that keeps its format of today (`0x55XX` in
//! [`crate::ids`]), on any of these streams.

use alloc::vec::Vec;

use super::input::MAX_LONG_EVENT;
use super::{Fields, MAX_CONTROLLERS};
use crate::input_repeat::CHANNELS;

/// Types with this bit change something. One the reader doesn't know is answered with
/// [`Urgent::Refused`]; any other unknown type is skipped.
pub const ACTION: u16 = 0x8000;

/// The hello's own limit. It is the first record on the urgent stream.
pub const MAX_HELLO: usize = 16 << 10;
/// Every record after the hello on the urgent stream.
pub const MAX_URGENT: usize = 1 << 10;
pub const MAX_TEXT: usize = 1280;
/// What is larger is fetched with a request.
pub const MAX_STATE: usize = 16 << 10;
/// A piece of the USB/IP stream; a transfer may take several.
pub const MAX_USB_DATA: usize = 256 << 10;
pub const MAX_USB: usize = MAX_USB_DATA + 4;

const HEAD_BYTES: usize = 4;
const USB_HEAD_BYTES: usize = 6;

/// Record types.
pub mod kind {
    use super::ACTION;
    pub const CLIENT_HELLO: u16 = 1;
    pub const HOST_HELLO: u16 = 2;
    pub const BULK_HELLO: u16 = 3;
    pub const REFUSED: u16 = 4;
    pub const TRACK_READY: u16 = 16;
    pub const TRACK_CHANGED: u16 = 17;
    pub const TRACK_ENDED: u16 = 18;
    pub const FOCUS_LOST: u16 = 19;
    pub const CURSOR_SHAPE: u16 = 32;
    pub const CLIPBOARD_OFFER: u16 = 33;
    pub const CHANGED: u16 = 34;
    pub const SUBSCRIPTION_ENDED: u16 = 35;
    pub const BATTERY: u16 = 36;
    pub const HEARTBEAT: u16 = 37;
    pub const LONG_EDGE: u16 = 48;
    pub const MESSAGE: u16 = 64;
    pub const USB_DATA: u16 = 80;
    pub const CANCEL: u16 = ACTION | 1;
    pub const STOP: u16 = ACTION | 2;
    pub const REVOKE: u16 = ACTION | 3;
    pub const MOTOR_ZERO: u16 = ACTION | 4;
    pub const TRACK_PAUSE: u16 = ACTION | 5;
    pub const MESSAGE_ACTION: u16 = ACTION | MESSAGE;
}

/// A whole record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub kind: u16,
    pub body: &'a [u8],
}

/// The record's length is past its stream's limit: reset the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong;

/// The record at the front of `bytes` and the bytes it takes, `None` while it isn't whole.
/// `limit` is the stream's: a reader never holds more than that and the head.
pub fn next(bytes: &[u8], limit: usize) -> Result<Option<(Record<'_>, usize)>, TooLong> {
    let mut f = Fields(bytes);
    let (Some(kind), Some(len)) = (f.u16(), f.u16()) else {
        return Ok(None);
    };
    whole(kind, usize::from(len), f.0, limit, HEAD_BYTES)
}

/// [`next`] on a USB stream.
pub fn next_usb(bytes: &[u8]) -> Result<Option<(Record<'_>, usize)>, TooLong> {
    let mut f = Fields(bytes);
    let (Some(kind), Some(len)) = (f.u16(), f.u32()) else {
        return Ok(None);
    };
    whole(kind, len as usize, f.0, MAX_USB, USB_HEAD_BYTES)
}

fn whole(
    kind: u16,
    len: usize,
    rest: &[u8],
    limit: usize,
    head: usize,
) -> Result<Option<(Record<'_>, usize)>, TooLong> {
    if len > limit {
        return Err(TooLong);
    }
    Ok(rest
        .get(..len)
        .map(|body| (Record { kind, body }, head + len)))
}

/// Appends a record of what `body` writes; false, with `out` as it was, past `limit`.
pub(super) fn append(
    out: &mut Vec<u8>,
    kind: u16,
    limit: usize,
    body: impl FnOnce(&mut Vec<u8>),
) -> bool {
    let start = out.len();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    body(out);
    let len = out.len() - start - HEAD_BYTES;
    match u16::try_from(len) {
        Ok(short) if len <= limit => {
            out[start + 2..start + 4].copy_from_slice(&short.to_le_bytes());
            true
        }
        _ => {
            out.truncate(start);
            false
        }
    }
}

/// Bytes with their length before them, so that fields can follow.
fn put_sized(out: &mut Vec<u8>, bytes: &[u8]) {
    // One that doesn't fit makes the record too long as well.
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn sized<'a>(f: &mut Fields<'a>) -> Option<&'a [u8]> {
    let len = f.u16()?;
    f.bytes(usize::from(len))
}

/// A control message in its format of today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message<'a> {
    /// The other side must know it: it is refused if not.
    pub action: bool,
    /// The track it is about, or the controller for a controller's message; 0 for the session.
    pub scope: u16,
    /// That track's epoch or that controller's generation. Another one is dropped.
    pub epoch: u16,
    /// Its id in [`crate::ids`].
    pub id: u16,
    pub payload: &'a [u8],
}

impl<'a> Message<'a> {
    /// Appends the record; false, with `out` as it was, past the stream's `limit`.
    pub fn encode_into(&self, out: &mut Vec<u8>, limit: usize) -> bool {
        let kind = if self.action {
            kind::MESSAGE_ACTION
        } else {
            kind::MESSAGE
        };
        append(out, kind, limit, |out| {
            out.extend_from_slice(&self.scope.to_le_bytes());
            out.extend_from_slice(&self.epoch.to_le_bytes());
            out.extend_from_slice(&self.id.to_le_bytes());
            put_sized(out, self.payload);
        })
    }

    /// `None` for another record.
    pub fn decode(record: Record<'a>) -> Option<Self> {
        let mut f = Fields(record.body);
        Some(Self {
            action: match record.kind {
                kind::MESSAGE => false,
                kind::MESSAGE_ACTION => true,
                _ => return None,
            },
            scope: f.u16()?,
            epoch: f.u16()?,
            id: f.u16()?,
            payload: sized(&mut f)?,
        })
    }
}

/// Why something was refused, ended or changed. Readers show one they don't know as
/// [`reason::OTHER`].
pub mod reason {
    pub const OTHER: u16 = 0;
    /// The reader doesn't know this action.
    pub const UNKNOWN: u16 = 1;
    /// The device has no right to it, or has lost it.
    pub const NO_RIGHT: u16 = 2;
    /// What it was about is gone: a window, a display, a controller.
    pub const GONE: u16 = 3;
    /// It was asked for.
    pub const ASKED: u16 = 4;
    pub const ENCODER: u16 = 5;
    /// Another size, codec or colour, or another source for the same track.
    pub const SIZE: u16 = 6;
    pub const CODEC: u16 = 7;
    pub const COLOUR: u16 = 8;
    pub const SOURCE: u16 = 9;
    /// Another device has it now.
    pub const MOVED: u16 = 10;
    pub const LOCKED: u16 = 11;
    /// A track goes on after [`super::Urgent::TrackPause`].
    pub const RESUMED: u16 = 12;
    /// Windows moved the console to another session; the host restarts for it.
    pub const SESSION_SWITCH: u16 = 13;
}

/// What [`Urgent::Stop`] and [`Urgent::Revoke`] name.
pub mod target {
    /// All the device has here; the id is 0.
    pub const DEVICE: u8 = 1;
    pub const ATTACHMENT: u8 = 2;
    pub const TRACK: u8 = 3;
    /// A speed test or keep-awake.
    pub const TEST: u8 = 4;
    pub const USB: u8 = 5;
}

/// A record on the urgent stream after the hellos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgent<'a> {
    /// An action of type `kind` had no effect.
    Refused {
        kind: u16,
        reason: u16,
    },
    /// A track's first picture of this epoch is there, or its sound begins.
    TrackReady {
        track: u16,
        epoch: u16,
        /// 0 for sound.
        picture: u32,
        /// A sound track's format revision, which its packets name
        /// ([`super::datagram::Sound::format`]); 0 for pictures.
        format: u8,
    },
    /// A new epoch, and why. Its keyframe may be faster than this.
    TrackChanged {
        track: u16,
        epoch: u16,
        reason: u16,
        /// As in [`Self::TrackReady`].
        format: u8,
    },
    TrackEnded {
        track: u16,
        reason: u16,
    },
    /// The PC refused the focus with this lease and the click with it, or its surface is gone
    /// ([`super::input`]).
    FocusLost {
        lease: u16,
    },
    /// Cancels an operation or transfer, if it still can be.
    Cancel {
        operation: u64,
    },
    /// Ends one of the sender's own things ([`target`]).
    Stop {
        what: u8,
        id: u32,
    },
    /// Took it away, for `reason`.
    Revoke {
        what: u8,
        id: u32,
        reason: u16,
    },
    /// Stop a controller's motors with the next [`super::datagram::haptic::LEVELS`] counter.
    MotorZero {
        controller: u8,
        generation: u16,
        counter: u16,
    },
    /// Nightjar sets the desired state of its own picture track. Last on urgent wins, even
    /// across an epoch change. Repeating the current state does nothing. Ignore requests for
    /// ended tracks: [`Self::TrackEnded`] is final and already on its way.
    ///
    /// Paused (1, running is 0): stop sending to this viewer indefinitely. Stop capture and
    /// encoding only when no other viewer needs them. Sound, input and the connection continue.
    /// On resume the PC sends [`Self::TrackChanged`] with [`reason::RESUMED`] (12), a new epoch
    /// and a keyframe for this viewer. Other viewers keep their epochs. Neither a late change
    /// nor its keyframe can undo a later pause. After reconnect all tracks start running.
    TrackPause {
        track: u16,
        paused: bool,
    },
    Message(Message<'a>),
}

impl<'a> Urgent<'a> {
    /// Appends the record; false, with `out` as it was, past [`MAX_URGENT`].
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        let kind = match self {
            Self::Refused { .. } => kind::REFUSED,
            Self::TrackReady { .. } => kind::TRACK_READY,
            Self::TrackChanged { .. } => kind::TRACK_CHANGED,
            Self::TrackEnded { .. } => kind::TRACK_ENDED,
            Self::FocusLost { .. } => kind::FOCUS_LOST,
            Self::Cancel { .. } => kind::CANCEL,
            Self::Stop { .. } => kind::STOP,
            Self::Revoke { .. } => kind::REVOKE,
            Self::MotorZero { controller, .. } if *controller >= MAX_CONTROLLERS => return false,
            Self::MotorZero { .. } => kind::MOTOR_ZERO,
            Self::TrackPause { .. } => kind::TRACK_PAUSE,
            Self::Message(message) => return message.encode_into(out, MAX_URGENT),
        };
        append(out, kind, MAX_URGENT, |out| match *self {
            Self::Refused { kind, reason } => {
                out.extend_from_slice(&kind.to_le_bytes());
                out.extend_from_slice(&reason.to_le_bytes());
            }
            Self::TrackReady {
                track,
                epoch,
                picture,
                format,
            } => {
                out.extend_from_slice(&track.to_le_bytes());
                out.extend_from_slice(&epoch.to_le_bytes());
                out.extend_from_slice(&picture.to_le_bytes());
                out.push(format);
            }
            Self::TrackChanged {
                track,
                epoch,
                reason,
                format,
            } => {
                out.extend_from_slice(&track.to_le_bytes());
                out.extend_from_slice(&epoch.to_le_bytes());
                out.extend_from_slice(&reason.to_le_bytes());
                out.push(format);
            }
            Self::TrackEnded { track, reason } => {
                out.extend_from_slice(&track.to_le_bytes());
                out.extend_from_slice(&reason.to_le_bytes());
            }
            Self::FocusLost { lease } => out.extend_from_slice(&lease.to_le_bytes()),
            Self::Cancel { operation } => out.extend_from_slice(&operation.to_le_bytes()),
            Self::Stop { what, id } => {
                out.push(what);
                out.extend_from_slice(&id.to_le_bytes());
            }
            Self::Revoke { what, id, reason } => {
                out.push(what);
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&reason.to_le_bytes());
            }
            Self::MotorZero {
                controller,
                generation,
                counter,
            } => {
                out.push(controller);
                out.extend_from_slice(&generation.to_le_bytes());
                out.extend_from_slice(&counter.to_le_bytes());
            }
            Self::TrackPause { track, paused } => {
                out.extend_from_slice(&track.to_le_bytes());
                out.push(u8::from(paused));
            }
            Self::Message(_) => {}
        })
    }

    /// `None` for a record that is broken or belongs elsewhere, and for one this version doesn't
    /// know: refuse that one if its type has [`ACTION`], skip it otherwise.
    pub fn decode(record: Record<'a>) -> Option<Self> {
        let mut f = Fields(record.body);
        Some(match record.kind {
            kind::REFUSED => Self::Refused {
                kind: f.u16()?,
                reason: f.u16()?,
            },
            kind::TRACK_READY => Self::TrackReady {
                track: f.u16()?,
                epoch: f.u16()?,
                picture: f.u32()?,
                format: f.u8()?,
            },
            kind::TRACK_CHANGED => Self::TrackChanged {
                track: f.u16()?,
                epoch: f.u16()?,
                reason: f.u16()?,
                format: f.u8()?,
            },
            kind::TRACK_ENDED => Self::TrackEnded {
                track: f.u16()?,
                reason: f.u16()?,
            },
            kind::FOCUS_LOST => Self::FocusLost { lease: f.u16()? },
            kind::CANCEL => Self::Cancel {
                operation: f.u64()?,
            },
            kind::STOP => Self::Stop {
                what: f.u8()?,
                id: f.u32()?,
            },
            kind::REVOKE => Self::Revoke {
                what: f.u8()?,
                id: f.u32()?,
                reason: f.u16()?,
            },
            kind::MOTOR_ZERO => Self::MotorZero {
                controller: f.u8().filter(|id| *id < MAX_CONTROLLERS)?,
                generation: f.u16()?,
                counter: f.u16()?,
            },
            kind::TRACK_PAUSE => Self::TrackPause {
                track: f.u16()?,
                paused: f.u8().filter(|paused| *paused <= 1)? == 1,
            },
            _ => Self::Message(Message::decode(record)?),
        })
    }
}

/// The pointer's picture in [`State::CursorShape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cursor {
    Hidden = 0,
    /// The system's own arrow.
    Default = 1,
    /// The image with this id, fetched with a request when it isn't known yet.
    Image = 2,
}

/// [`State::ClipboardOffer`]'s formats.
pub mod clipboard {
    pub const TEXT: u16 = 1 << 0;
    pub const IMAGE: u16 = 1 << 1;
    pub const FILES: u16 = 1 << 2;
}

/// What [`State::Changed`] and the subscriptions name.
pub mod resource {
    pub const SESSION: u16 = 1;
    pub const GUESTS: u16 = 2;
    pub const ACCESS: u16 = 3;
    pub const DISPLAYS: u16 = 4;
    pub const CLIPBOARD: u16 = 5;
    pub const AUDIO: u16 = 6;
    pub const HOST: u16 = 7;
}

/// [`State::Changed`]: the resource is too large for a record. Fetch it with a request.
pub const FETCH: u8 = 1;

/// A record on the state stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State<'a> {
    Heartbeat,
    CursorShape {
        track: u16,
        cursor: Cursor,
        id: u32,
    },
    /// The sender's clipboard has something new. Nothing is sent before it is asked for.
    ClipboardOffer {
        revision: u64,
        formats: u16,
        size: u64,
    },
    /// A subscribed resource, whole, as of `revision`.
    Changed {
        resource: u16,
        flags: u8,
        revision: u64,
        json: &'a [u8],
    },
    SubscriptionEnded {
        resource: u16,
        reason: u16,
    },
    /// As Moonlight's battery packet: its state, and percent or 255 when unknown.
    Battery {
        controller: u8,
        generation: u16,
        state: u8,
        percent: u8,
    },
    Message(Message<'a>),
}

impl<'a> State<'a> {
    /// Appends the record; false, with `out` as it was, past [`MAX_STATE`].
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        let kind = match self {
            Self::CursorShape { .. } => kind::CURSOR_SHAPE,
            Self::ClipboardOffer { .. } => kind::CLIPBOARD_OFFER,
            Self::Changed { .. } => kind::CHANGED,
            Self::SubscriptionEnded { .. } => kind::SUBSCRIPTION_ENDED,
            Self::Battery { controller, .. } if *controller >= MAX_CONTROLLERS => return false,
            Self::Battery { .. } => kind::BATTERY,
            Self::Heartbeat => kind::HEARTBEAT,
            Self::Message(message) => return message.encode_into(out, MAX_STATE),
        };
        append(out, kind, MAX_STATE, |out| match *self {
            Self::CursorShape { track, cursor, id } => {
                out.extend_from_slice(&track.to_le_bytes());
                out.push(cursor as u8);
                out.extend_from_slice(&id.to_le_bytes());
            }
            Self::ClipboardOffer {
                revision,
                formats,
                size,
            } => {
                out.extend_from_slice(&revision.to_le_bytes());
                out.extend_from_slice(&formats.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
            }
            Self::Changed {
                resource,
                flags,
                revision,
                json,
            } => {
                out.extend_from_slice(&resource.to_le_bytes());
                out.push(flags);
                out.extend_from_slice(&revision.to_le_bytes());
                put_sized(out, json);
            }
            Self::SubscriptionEnded { resource, reason } => {
                out.extend_from_slice(&resource.to_le_bytes());
                out.extend_from_slice(&reason.to_le_bytes());
            }
            Self::Heartbeat => {}
            Self::Battery {
                controller,
                generation,
                state,
                percent,
            } => {
                out.push(controller);
                out.extend_from_slice(&generation.to_le_bytes());
                out.extend_from_slice(&[state, percent]);
            }
            Self::Message(_) => {}
        })
    }

    /// As [`Urgent::decode`].
    pub fn decode(record: Record<'a>) -> Option<Self> {
        let mut f = Fields(record.body);
        Some(match record.kind {
            kind::CURSOR_SHAPE => Self::CursorShape {
                track: f.u16()?,
                cursor: match f.u8()? {
                    0 => Cursor::Hidden,
                    2 => Cursor::Image,
                    _ => Cursor::Default,
                },
                id: f.u32()?,
            },
            kind::CLIPBOARD_OFFER => Self::ClipboardOffer {
                revision: f.u64()?,
                formats: f.u16()?,
                size: f.u64()?,
            },
            kind::CHANGED => Self::Changed {
                resource: f.u16()?,
                flags: f.u8()?,
                revision: f.u64()?,
                json: sized(&mut f)?,
            },
            kind::SUBSCRIPTION_ENDED => Self::SubscriptionEnded {
                resource: f.u16()?,
                reason: f.u16()?,
            },
            kind::HEARTBEAT => Self::Heartbeat,
            kind::BATTERY => Self::Battery {
                controller: f.u8().filter(|id| *id < MAX_CONTROLLERS)?,
                generation: f.u16()?,
                state: f.u8()?,
                percent: f.u8()?,
            },
            _ => Self::Message(Message::decode(record)?),
        })
    }
}

/// The record on the text stream: an edge too long for the input log, which takes its place among
/// its device's edges by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Long<'a> {
    pub round: u16,
    pub device: u8,
    pub number: u32,
    /// The bytes of a [`super::input::Event`]. Longer text takes several, cut between characters.
    pub event: &'a [u8],
}

impl<'a> Long<'a> {
    /// Appends the record; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        self.valid()
            && append(out, kind::LONG_EDGE, MAX_TEXT, |out| {
                out.extend_from_slice(&self.round.to_le_bytes());
                out.push(self.device);
                out.extend_from_slice(&self.number.to_le_bytes());
                put_sized(out, self.event);
            })
    }

    /// `None` for another record. An event this version doesn't know still counts.
    pub fn decode(record: Record<'a>) -> Option<Self> {
        let mut f = Fields(record.body);
        let long = Self {
            round: f.u16()?,
            device: f.u8()?,
            number: f.u32()?,
            event: sized(&mut f)?,
        };
        (record.kind == kind::LONG_EDGE && long.valid()).then_some(long)
    }

    fn valid(&self) -> bool {
        self.round != 0
            && usize::from(self.device) < CHANNELS
            && self.number != 0
            && (1..=MAX_LONG_EVENT).contains(&self.event.len())
    }
}

/// A record on a USB stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usb<'a> {
    /// The next bytes of the device's USB/IP stream ([`crate::usbip`]), cut anywhere.
    Data(&'a [u8]),
    /// [`crate::usb`]'s messages: attach, status, detach.
    Message(Message<'a>),
}

impl<'a> Usb<'a> {
    /// Appends the record; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        let start = out.len();
        let kind = match self {
            Self::Data(bytes) if bytes.is_empty() || bytes.len() > MAX_USB_DATA => return false,
            Self::Data(bytes) => {
                out.extend_from_slice(&kind::USB_DATA.to_le_bytes());
                out.extend_from_slice(&(4 + bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(bytes);
                return true;
            }
            Self::Message(message) => message,
        };
        if !kind.encode_into(out, MAX_URGENT) {
            return false;
        }
        // The same record with the longer length.
        out.splice(start + HEAD_BYTES..start + HEAD_BYTES, [0; 2]);
        true
    }

    /// As [`Urgent::decode`].
    pub fn decode(record: Record<'a>) -> Option<Self> {
        if record.kind != kind::USB_DATA {
            return Message::decode(record).map(Self::Message);
        }
        let mut f = Fields(record.body);
        let len = f.u32()? as usize;
        let bytes = f.bytes(len)?;
        (1..=MAX_USB_DATA)
            .contains(&bytes.len())
            .then_some(Self::Data(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_record_past_its_streams_limit_is_refused_before_its_bytes_come() {
        let head = |len: u16| [&9u16.to_le_bytes()[..], &len.to_le_bytes()].concat();
        assert_eq!(next(&head(1024), MAX_URGENT), Ok(None));
        assert_eq!(next(&head(1025), MAX_URGENT), Err(TooLong));
        assert_eq!(next(&head(4)[..3], MAX_URGENT), Ok(None));
        let usb = |len: u32| [&9u16.to_le_bytes()[..], &len.to_le_bytes()].concat();
        assert_eq!(next_usb(&usb(MAX_USB as u32)), Ok(None));
        assert_eq!(next_usb(&usb(MAX_USB as u32 + 1)), Err(TooLong));
        assert_eq!(next_usb(&usb(u32::MAX)), Err(TooLong));
    }

    #[test]
    fn records_follow_each_other_and_unknown_ones_are_told_apart() {
        let first = Urgent::Cancel { operation: 5 };
        let mut stream = Vec::new();
        assert!(first.encode_into(&mut stream));
        stream.extend_from_slice(&[9, 0, 1, 0, 0xFF]); // unknown, skipped
        stream.extend_from_slice(&[9, 0x80, 0, 0]); // unknown action
        let (record, used) = next(&stream, MAX_URGENT).unwrap().unwrap();
        assert_eq!(Urgent::decode(record), Some(first));
        let (record, more) = next(&stream[used..], MAX_URGENT).unwrap().unwrap();
        assert_eq!((Urgent::decode(record), record.kind & ACTION), (None, 0));
        let (record, last) = next(&stream[used + more..], MAX_URGENT).unwrap().unwrap();
        assert_eq!(
            (Urgent::decode(record), record.kind & ACTION),
            (None, ACTION)
        );
        assert_eq!(used + more + last, stream.len());
    }

    #[test]
    fn a_track_is_paused_or_not() {
        for (paused, expected) in [(0, Some(false)), (1, Some(true)), (2, None), (255, None)] {
            let record = Record {
                kind: kind::TRACK_PAUSE,
                body: &[3, 0, paused],
            };
            let expected = expected.map(|paused| Urgent::TrackPause { track: 3, paused });
            assert_eq!(Urgent::decode(record), expected, "{paused}");
        }
    }

    #[test]
    fn what_does_not_fit_leaves_nothing_behind() {
        let mut out = vec![1, 2, 3];
        let long = vec![0; MAX_STATE];
        let changed = |json| State::Changed {
            resource: 1,
            flags: 0,
            revision: 1,
            json,
        };
        assert!(!changed(&long).encode_into(&mut out));
        assert!(!changed(&vec![0; 70_000]).encode_into(&mut out));
        let message = Message {
            action: false,
            scope: 0,
            epoch: 0,
            id: 0x5548,
            payload: &long[..1017],
        };
        assert!(!Urgent::Message(message).encode_into(&mut out));
        assert!(!Usb::Message(message).encode_into(&mut out));
        assert!(!Usb::Data(&[]).encode_into(&mut out));
        assert!(!Usb::Data(&vec![0; MAX_USB_DATA + 1]).encode_into(&mut out));
        for (device, number, event) in [
            (2, 1, &[][..]),
            (2, 0, &[1]),
            (CHANNELS as u8, 1, &[1]),
            (2, 1, &[0; MAX_LONG_EVENT + 1]),
        ] {
            let long = Long {
                round: 1,
                device,
                number,
                event,
            };
            assert!(!long.encode_into(&mut out));
        }
        assert_eq!(out, [1, 2, 3]);
        assert!(State::Message(message).encode_into(&mut out));
    }

    #[test]
    fn native_stream_attachment_and_track_lifetime() {
        use Urgent::*;
        let cases: &[(Urgent<'_>, &[u8])] = &[
            (
                TrackReady {
                    track: 1,
                    epoch: 1,
                    picture: 1,
                    format: 0,
                },
                &[16, 0, 9, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0],
            ),
            (
                TrackPause {
                    track: 1,
                    paused: true,
                },
                &[5, 128, 3, 0, 1, 0, 1],
            ),
            (
                TrackChanged {
                    track: 1,
                    epoch: 2,
                    reason: reason::RESUMED,
                    format: 0,
                },
                &[17, 0, 7, 0, 1, 0, 2, 0, 12, 0, 0],
            ),
            (
                TrackEnded {
                    track: 1,
                    reason: reason::ASKED,
                },
                &[18, 0, 4, 0, 1, 0, 4, 0],
            ),
            (
                Stop {
                    what: target::ATTACHMENT,
                    id: 77,
                },
                &[2, 128, 5, 0, 2, 77, 0, 0, 0],
            ),
        ];
        for (event, bytes) in cases {
            let mut encoded = Vec::new();
            assert!(event.encode_into(&mut encoded));
            assert_eq!(encoded.as_slice(), *bytes);
            let (record, used) = next(bytes, MAX_URGENT).unwrap().unwrap();
            assert_eq!(used, bytes.len());
            assert_eq!(Urgent::decode(record), Some(*event));
        }
    }
}
