//! Bridge blocking HTTP workers to independent request streams. The dispatch boundary is
//! deliberately conservative: once submitted to Quinn, a missing answer is not proof of failure.
use super::{CONNECT, Pages, Policy};
use nightjar_engine::http::{
    Error, crypto,
    page::{Call, Transport, unknown_outcome},
    transport::{Cancel, Response},
};
use rubylight_native::{
    Answer, Connection, Request,
    wire::{
        route::{Headers, REQUEST_HEADERS, RouteAnswer, RouteRequest},
        stream::{self, close, method},
    },
};
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

pub(super) struct Live {
    pub connection: Connection,
    pub runtime: Handle,
    pub push: Arc<super::push::Push>,
    pub run: [u8; 16],
}

#[derive(Default)]
enum Phase {
    #[default]
    Connecting,
    Ready(Arc<Live>),
    Closed,
}

#[derive(Default)]
pub(super) struct Link {
    pub(super) timed_out: OnceLock<Instant>,
    phase: Mutex<Phase>,
    changed: Condvar,
}

impl Link {
    pub(super) fn current(&self) -> Option<Arc<Live>> {
        match &*self.phase.lock().unwrap() {
            Phase::Ready(live) if !live.push.stale() => Some(live.clone()),
            _ => None,
        }
    }

    pub fn ready(&self, live: Arc<Live>) {
        let mut phase = self.phase.lock().unwrap();
        if matches!(*phase, Phase::Connecting) {
            *phase = Phase::Ready(live);
            self.changed.notify_all();
        }
    }

    pub fn reconnect(&self) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if matches!(*phase, Phase::Ready(_)) {
            *phase = Phase::Connecting;
            return true;
        }
        false
    }

    /// Page navigation stops accepting control work while active transfers
    /// drain. The page task owns the connection until the last caller exits.
    pub fn detach(&self) {
        *self.phase.lock().unwrap() = Phase::Closed;
        self.changed.notify_all();
    }
    pub fn close(&self) {
        let old = std::mem::replace(&mut *self.phase.lock().unwrap(), Phase::Closed);
        self.changed.notify_all();
        if let Phase::Ready(live) = old {
            live.connection.close(close::DONE);
        }
    }

    fn wait(&self, previous: Option<&Live>, cancel: &Cancel) -> Result<Arc<Live>, Error> {
        // A reset of just this stream leaves the other requests and subscriptions alive.
        let deadline = Instant::now() + CONNECT;
        let mut phase = self.phase.lock().unwrap();
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match &*phase {
                Phase::Closed => return Err(unavailable()),
                Phase::Ready(now) if previous.is_some_and(|p| p.run != now.run) => {
                    return Err(unavailable());
                }
                Phase::Ready(now) if previous.is_none() && now.push.stale() => {
                    return Err(unavailable());
                }
                Phase::Ready(now) if now.connection.close_reason().is_none() => {
                    return Ok(now.clone());
                }
                _ => (),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(unavailable());
            }
            phase = self
                .changed
                .wait_timeout(phase, left.min(CANCEL_POLL))
                .unwrap()
                .0;
        }
    }
}

const CANCEL_POLL: Duration = Duration::from_millis(50);

pub(super) fn operation(method: &str) -> Option<u64> {
    if method == "GET" {
        return Some(0);
    }
    static START: OnceLock<u32> = OnceLock::new();
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let start = *START.get_or_init(|| u32::from_le_bytes(crypto::random()));
    let n = NEXT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()?;
    Some(stream::operation(start, n))
}

pub(super) fn response(answer: Answer) -> io::Result<Response> {
    let route = RouteAnswer::decode(&answer.json).ok_or(io::ErrorKind::InvalidData)?;
    let mut headers: Vec<_> = route
        .headers
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    if let Some(kind) = &route.kind {
        headers.push(("content-type".into(), kind.clone()));
    }
    Ok(Response {
        status: answer.status,
        reason: String::new(),
        content_type: route.kind,
        headers,
        body: answer.body,
    })
}

// The shared list contains only side-effect-free GETs. In particular it excludes
// legacy launch/quit and unbounded transfers, even when they use the same verb.
fn limits(method: &str, target: &str, bytes: usize) -> Option<usize> {
    let route = rubylight_native::routes::lookup(method, target)?;
    (bytes <= route.request_limit).then_some(route.reply_limit)
}

impl Pages {
    /// Let the loopback benchmark time the handshake without polling the page.
    #[cfg(feature = "test-support")]
    pub fn wait_ready(&self, budget: Duration) -> bool {
        let link = self.page.lock().unwrap().as_ref().map(|p| p.link.clone());
        let Some(link) = link else { return false };
        let (phase, _) = link
            .changed
            .wait_timeout_while(link.phase.lock().unwrap(), budget, |phase| {
                matches!(phase, Phase::Connecting)
            })
            .unwrap();
        matches!(&*phase, Phase::Ready(live) if !live.push.stale())
    }

    pub fn road(&self) -> Option<&'static str> {
        let pages = self.page.lock().unwrap();
        let page = pages.as_ref()?;
        Some(if page.link.current().is_some() {
            "Native"
        } else if page.policy == Policy::Automatic {
            "Moonlight"
        } else {
            "Native unavailable"
        })
    }

    /// Whether a page has a live native connection.
    pub fn connected(&self) -> Option<bool> {
        let pages = self.page.lock().unwrap();
        Some(pages.as_ref()?.link.current().is_some())
    }
}

impl Transport for Pages {
    fn status(
        &self,
        peer: &nightjar_engine::http::page::Peer,
    ) -> Option<nightjar_engine::http::ServerInfo> {
        let pages = self.page.lock().unwrap();
        let page = pages.as_ref().filter(|p| *p.target == *peer)?;
        let live = page.link.current()?;
        let mut info = live.push.status(peer.base)?;
        info.connected_peer = Some(std::net::SocketAddr::new(
            live.connection.remote_address().ip().to_canonical(),
            peer.https,
        ));
        Some(info)
    }

    fn send(&self, call: Call<'_>) -> Option<Result<Response, Error>> {
        let limit = limits(
            call.method,
            call.request.target,
            call.body.map_or(0, |b| b.bytes.len()),
        )?
        .min(call.request.body_limit);
        // An unsupported header leaves the whole request on HTTPS. Never drop a precondition.
        let headers = call
            .headers
            .iter()
            .map(|(name, value)| {
                let key = REQUEST_HEADERS
                    .into_iter()
                    .find(|k| k.eq_ignore_ascii_case(name))?;
                Some((key, (*value).to_owned()))
            })
            .collect::<Option<Headers>>()?;
        let (link, required) = {
            let pages = self.page.lock().unwrap();
            let page = pages.as_ref().filter(|p| *p.target == call.peer)?;
            (page.link.clone(), page.policy != Policy::Automatic)
        };
        if call.cancel.is_cancelled() {
            return Some(Err(Error::Cancelled));
        }
        let live = if required {
            match link.wait(None, call.cancel) {
                Ok(live) => live,
                Err(error) => return Some(Err(error)),
            }
        } else {
            // Never delay automatic HTTPS for an unproven UDP connection.
            link.current()?
        };
        exchange(call, &link, live, limit, headers).or_else(|| required.then(|| Err(unavailable())))
    }
}

fn unavailable() -> Error {
    Error::Io(io::Error::other(
        "The native connection to this PC is unavailable.",
    ))
}

fn exchange(
    call: Call<'_>,
    link: &Link,
    live: Arc<Live>,
    limit: usize,
    headers: Headers,
) -> Option<Result<Response, Error>> {
    let request = call.request;
    let budget = request.timeouts.read?;
    let deadline = Instant::now() + budget;
    if call.cancel.is_cancelled() {
        return Some(Err(Error::Cancelled));
    }
    if call.method == "GET"
        && headers.is_empty()
        && let Some(reply) = live.push.get(request.target, request.body_limit)
    {
        return Some(Ok(reply));
    }
    let route = RouteRequest {
        verb: call.method.into(),
        headers,
        target: format!("/{}", request.target),
        kind: call
            .body
            .filter(|b| !b.content_type.is_empty())
            .map(|b| b.content_type.to_owned()),
        bytes: call.body.map_or(0, |b| b.bytes.len() as u64),
    };
    let outgoing = Request {
        method: method::ROUTE,
        operation: operation(call.method)?,
        json: route.encode().ok()?.into_bytes(),
        body: call.body.map_or_else(Vec::new, |b| b.bytes.to_vec()),
    };
    let id = outgoing.operation;
    let (tx, rx) = mpsc::sync_channel(1);
    let connection = live.connection.clone();
    let task = live.runtime.spawn(async move {
        // Losing the waiting caller must not send STOP_SENDING for a live change.
        // Give the host its full dispatch budget, bounded even if it never responds.
        let answer = tokio::time::timeout(
            budget.max(Duration::from_secs(30)),
            connection.request(&outgoing, limit),
        )
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        .and_then(response);
        let _ = tx.send(answer);
    });
    match receive(rx, deadline, call.cancel) {
        Ok(reply) => Some(Ok(reply)),
        Err(Error::Cancelled) if id != 0 => Some(Err(unknown_outcome())),
        Err(Error::Cancelled) => {
            task.abort();
            Some(Err(Error::Cancelled))
        }
        Err(_) if id == 0 => {
            task.abort();
            None
        }
        // Only OPERATION may follow a missing answer, once, on this PC run.
        Err(_) => Some(
            link.wait(Some(&live), call.cancel)
                .map_err(|_| unknown_outcome())
                .and_then(|next| recover(&next, id, call.peer.second, limit, call.cancel)),
        ),
    }
}

fn receive<T>(
    rx: mpsc::Receiver<io::Result<T>>,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<T, Error> {
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(CANCEL_POLL)) {
            Ok(reply) => return reply.map_err(Error::Io),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe).into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) if left.is_zero() => {
                return Err(io::Error::from(io::ErrorKind::TimedOut).into());
            }
            Err(_) => (),
        }
    }
}

fn recover(
    live: &Live,
    operation: u64,
    second: bool,
    limit: usize,
    cancel: &Cancel,
) -> Result<Response, Error> {
    let check = Request {
        method: method::OPERATION,
        operation,
        json: if second {
            br#"{"second_screen":true}"#.to_vec()
        } else {
            b"{}".to_vec()
        },
        body: Vec::new(),
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let conn = live.connection.clone();
    let task = live.runtime.spawn(async move {
        let reply = conn
            .request(&check, limit.min(256 << 10))
            .await
            .and_then(outcome);
        let _ = tx.send(reply);
    });
    // The host can spend two seconds waiting for the original handler.
    let result = receive(rx, Instant::now() + Duration::from_secs(4), cancel);
    task.abort();
    result.map_err(|_| unknown_outcome())
}

fn outcome(mut answer: Answer) -> io::Result<Response> {
    match answer.status {
        200 => {
            let value: serde_json::Value = serde_json::from_slice(&answer.json)?;
            answer.status = value["status"]
                .as_u64()
                .filter(|s| (100..=599).contains(s))
                .ok_or(io::ErrorKind::InvalidData)? as u16;
            response(answer)
        }
        // A 202 only means the handler is still running. Its eventual result may
        // be a refusal. Preserve the unknown outcome for every kind of change.
        _ => Err(io::ErrorKind::Other.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listed_reads_can_be_repeated_and_every_change_has_its_own_number() {
        let mut seen = std::collections::BTreeSet::new();
        for r in rubylight_native::routes::ROUTES {
            let id = operation(r.method).unwrap();
            if r.method == "GET" {
                assert_eq!(id, 0);
            } else {
                assert_ne!(id, 0);
                assert!(seen.insert(id));
            }
        }
        for path in [
            "launch",
            "cancel",
            "api/native/v1/files",
            "api/native/v1/folders/a/entries",
            "api/native/v1/folders/a/content",
            "api/v1/clipboard/blob",
            "api/native/v1/dvr/clips/id/content",
            "api/native/v1/future",
        ] {
            assert!(limits("GET", path, 0).is_none());
        }
        assert!(limits("GET", "api/native/v1/dvr", 0).is_some());
        assert!(limits("GET", "api/native/v1/dvr/clips", 0).is_some());
        assert!(limits("GET", "api/native/v1/folders", 0).is_some());
        assert!(limits("POST", "api/native/v1/dvr/clip", 128).is_some());
        assert!(limits("POST", "api/native/v1/dvr/record", 128).is_some());
        assert!(limits("DELETE", "api/native/v1/dvr/clips/clip-1", 0).is_some());
        assert!(limits("POST", "api/native/v1/library/update", 256 << 10).is_some());
        assert!(limits("POST", "api/native/v1/library/update", (256 << 10) + 1).is_none());
    }
}
