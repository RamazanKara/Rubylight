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
type Body = std::pin::Pin<Box<dyn Future<Output = (Fetch, Option<Vec<u8>>)> + Send>>;

/// Pump up to one fetch of each kind alongside a single STATE read. Dropping
/// the slot cancels a superseded request, without abandoning a partial header.
#[derive(Default)]
pub struct Pending {
    cursor: Option<Body>,
    // At most one text and one image. A compound copy must reach the
    // existing clipboard worker in offer order, even if PNG is smaller.
    copies: std::collections::VecDeque<(u16, Body)>,
}

impl Pending {
    pub fn start(&mut self, connection: &Connection, key: Fetch, size: Option<u64>) {
        if fetch::limit(key.kind).is_none() {
            return;
        }
        let connection = connection.clone();
        let body: Body = Box::pin(async move { (key, get(&connection, key, size).await) });
        if key.kind == fetch::CURSOR {
            self.cursor = Some(body);
        } else {
            self.copies.retain(|(kind, _)| *kind != key.kind);
            self.copies.push_back((key.kind, body));
        }
    }
    pub fn forget_cursor(&mut self) {
        self.cursor = None;
    }
    async fn next(&mut self) -> (Fetch, Option<Vec<u8>>) {
        use std::task::Poll;
        std::future::poll_fn(|cx| {
            if let Some(cursor) = &mut self.cursor
                && let Poll::Ready(result) = cursor.as_mut().poll(cx)
            {
                self.cursor = None;
                return Poll::Ready(result);
            }
            if let Some((_, body)) = self.copies.front_mut()
                && let Poll::Ready(result) = body.as_mut().poll(cx)
            {
                self.copies.pop_front();
                return Poll::Ready(result);
            }
            Poll::Pending
        })
        .await
    }
    pub async fn read<'a>(
        &mut self,
        stream: &mut crate::Stream,
        bytes: &'a mut Vec<u8>,
        mut receive: impl FnMut(Fetch, Vec<u8>),
    ) -> std::io::Result<crate::wire::record::Record<'a>> {
        let record = stream.read_record(bytes);
        tokio::pin!(record);
        loop {
            tokio::select! {
                record=&mut record=>return record,
                (key,body)=self.next()=> if let Some(body)=body {receive(key,body)},
            }
        }
    }
}

pub fn clipboard(key: Fetch, body: &[u8]) -> Option<Frame> {
    let frame = Frame::decode(body)?;
    (item(format(&frame)?, key.revision)? == key).then_some(frame)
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
    #[tokio::test]
    async fn native_input_compound_clipboard_preserves_offer_order() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = Fetch {
            kind: fetch::TEXT,
            revision: 1,
        };
        let image = Fetch {
            kind: fetch::IMAGE,
            revision: 2,
        };
        let mut pending = Pending::default();
        pending.copies.push_back((
            text.kind,
            Box::pin(async move {
                let _ = rx.await;
                (text, None)
            }),
        ));
        pending
            .copies
            .push_back((image.kind, Box::pin(async move { (image, None) })));
        // A ready image must not jump over the text sharing its token.
        tokio::select! {
            biased;
            _=pending.next()=>panic!("image overtook text"),
            ()=std::future::ready(())=>{}
        }
        tx.send(()).unwrap();
        assert_eq!(pending.next().await.0, text);
        assert_eq!(pending.next().await.0, image);
    }

    #[tokio::test]
    async fn native_input_fetch_does_not_stop_state_or_deliver_an_old_cursor() {
        use crate::tests::{connect, pair};
        use crate::wire::stream;
        let (server, client) = pair(false);
        let (host, device) = connect(&server, &client).await;
        let mut tx = host.open(stream::STATE).await.unwrap();
        let mut rx = device.accept().await.unwrap();
        let mut pending = Pending::default();
        pending.start(
            &device,
            Fetch {
                kind: fetch::CURSOR,
                revision: 1,
            },
            None,
        );
        let mut bytes = Vec::new();
        let unblock = async {
            let mut stalled = host.accept().await.unwrap();
            let request = stalled.read_request(|_, _| Ok(0)).await.unwrap();
            let key = Fetch::decode(&request.json).unwrap();
            assert_eq!(key.revision, 1);
            let mut msg = vec![];
            assert!(
                State::Battery {
                    controller: 1,
                    generation: 1,
                    state: 1,
                    percent: 10
                }
                .encode_into(&mut msg)
            );
            tx.write_record(&msg).await.unwrap();
            stalled
        };
        let (stalled, got) = tokio::join!(
            unblock,
            pending.read(&mut rx, &mut bytes, |_, _| panic!("premature body"))
        );
        assert!(matches!(
            State::decode(got.unwrap()),
            Some(State::Battery { .. })
        ));
        pending.forget_cursor();
        assert!(pending.cursor.is_none() && pending.copies.is_empty());
        drop(stalled);
    }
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
