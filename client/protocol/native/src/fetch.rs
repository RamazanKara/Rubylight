//! On-demand bodies of STATE descriptors. The room for an offer belongs
//! to one connection; a new revision replaces the last of the same kind.
use crate::{
    Answer, Connection, Request,
    wire::{
        record::{State, clipboard},
        route::{Fetch, RouteAnswer},
        stream::{fetch, method},
    },
};
use rubylight_protocol::clipboard_sync::{self as clip, Frame};
use std::sync::Mutex;

pub fn format(frame: &Frame) -> Option<u16> {
    match frame.kind {
        clip::KIND_TEXT if !frame.is_hello() && std::str::from_utf8(&frame.payload).is_ok() => {
            Some(clipboard::TEXT)
        }
        clip::KIND_PNG => Some(clipboard::IMAGE),
        // Larger images are handled by the existing authenticated blob route.
        clip::KIND_REF
            if clip::BlobRef::decode_json(&frame.payload)
                .is_some_and(|r| r.mime == clip::MIME_PNG) =>
        {
            Some(clipboard::IMAGE)
        }
        _ => None,
    }
}
pub fn item(formats: u16, revision: u64) -> Option<Fetch> {
    let kind = match formats {
        clipboard::TEXT => fetch::TEXT,
        clipboard::IMAGE => fetch::IMAGE,
        _ => return None,
    };
    Some(Fetch { kind, revision })
}

#[derive(Default)]
pub struct Offers(Mutex<Current>);
#[derive(Default)]
struct Current {
    next: u64,
    token: u32,
    slots: [Option<(Fetch, Vec<u8>)>; 3],
}
impl Offers {
    pub fn clear(&self) {
        self.0.lock().unwrap().slots = Default::default();
    }
    pub fn forget_cursor(&self) {
        self.0.lock().unwrap().slots[0] = None;
    }
    pub fn cursor(&self, id: u32, data: &[u8]) {
        self.0.lock().unwrap().slots[0] = Some((
            Fetch {
                kind: fetch::CURSOR,
                revision: id.into(),
            },
            data.to_vec(),
        ));
    }
    pub fn clipboard(&self, frame: &Frame) -> Option<State<'static>> {
        let formats = format(frame)?;
        let bytes = frame.encode()?;
        let size = bytes.len() as u64;
        let mut current = self.0.lock().unwrap();
        // The text and image in a compound clipboard update share a
        // non-zero token. A new copy supersedes both previous formats.
        if frame.token == 0 || current.token != frame.token {
            current.slots[1..].fill(None);
            current.token = frame.token;
        }
        current.next = current.next.checked_add(1)?;
        let revision = current.next;
        let key = item(formats, revision)?;
        current.slots[usize::from(key.kind - 1)] = Some((key, bytes));
        Some(State::ClipboardOffer {
            revision,
            formats,
            size,
        })
    }
    pub fn answer(&self, request: &Request, allowed: impl FnOnce(u16) -> bool) -> Answer {
        let refuse = |status| Answer {
            status,
            json: b"{}".to_vec(),
            body: vec![],
        };
        let Some(key) = Fetch::decode(&request.json).filter(|_| {
            request.method == method::FETCH && request.operation == 0 && request.body.is_empty()
        }) else {
            return refuse(400);
        };
        let Some(limit) = fetch::limit(key.kind) else {
            return refuse(400);
        };
        if !allowed(key.kind) {
            return refuse(403);
        }
        let current = self.0.lock().unwrap();
        let Some((_, body)) = current.slots[usize::from(key.kind - 1)]
            .as_ref()
            .filter(|(k, _)| *k == key)
        else {
            return refuse(410);
        };
        if body.len() > limit {
            return refuse(413);
        }
        Answer {
            status: 200,
            json: RouteAnswer {
                bytes: body.len() as u64,
                ..Default::default()
            }
            .encode()
            .unwrap()
            .into_bytes(),
            body: body.clone(),
        }
    }
}
pub async fn get(connection: &Connection, key: Fetch, size: Option<u64>) -> Option<Vec<u8>> {
    let max = fetch::limit(key.kind)?;
    if size.is_some_and(|s| s == 0 || s > max as u64) {
        return None;
    }
    let request = Request {
        method: method::FETCH,
        json: key.encode(),
        ..Default::default()
    };
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        connection.request(&request, max),
    )
    .await
    .ok()?
    .ok()?;
    (answer.status == 200 && size.is_none_or(|s| s == answer.body.len() as u64))
        .then_some(answer.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_input_fetch_vector_is_scoped_bounded_and_rechecked() {
        let offers = Offers::default();
        let request = Request {
            method: 24,
            json: br#"{"kind":2,"revision":1}"#.to_vec(),
            ..Default::default()
        };
        let key = Fetch::decode(&request.json).unwrap();
        assert_eq!(key.encode(), request.json);
        let mut frame = Frame {
            kind: clip::KIND_TEXT,
            token: 1,
            payload: vec![65; clip::MAX_PAYLOAD_BYTES],
        };
        let offer = offers.clipboard(&frame).unwrap();
        assert!(matches!(
            offer,
            State::ClipboardOffer {
                revision: 1,
                formats: clipboard::TEXT,
                size: 65500
            }
        ));
        assert_eq!(offers.answer(&request, |_| false).status, 403);
        assert_eq!(offers.answer(&request, |_| true).body.len(), 65500);
        let mut image = Frame {
            kind: clip::KIND_PNG,
            token: 1,
            payload: vec![0],
        };
        offers.clipboard(&image).unwrap();
        assert_eq!(offers.answer(&request, |_| true).status, 200);
        image.token = 2;
        offers.clipboard(&image).unwrap();
        assert_eq!(offers.answer(&request, |_| true).status, 410);
        frame.payload.push(1);
        assert!(offers.clipboard(&frame).is_none());
        frame.payload.truncate(1);
        offers.clipboard(&frame).unwrap();
        assert_eq!(offers.answer(&request, |_| true).status, 410);
        assert_eq!(
            offers
                .answer(
                    &Request {
                        json: Fetch {
                            kind: 4,
                            revision: 1
                        }
                        .encode(),
                        ..request
                    },
                    |_| true
                )
                .status,
            400
        );
    }
}
