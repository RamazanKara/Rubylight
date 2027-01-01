//! Bridge blocking HTTP workers to independent request streams. The dispatch boundary is
//! deliberately conservative: once submitted to Quinn, a missing answer is not proof of failure.
use super::{CONNECT, Pages};
use nightjar_engine::http::{
    Error, crypto,
    page::{Call, Transport},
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
    phase: Mutex<Phase>,
    changed: Condvar,
}

impl Link {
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

    pub fn close(&self) {
        let old = std::mem::replace(&mut *self.phase.lock().unwrap(), Phase::Closed);
        self.changed.notify_all();
        if let Phase::Ready(live) = old {
            live.connection.close(close::DONE);
        }
    }

    fn replacement(&self, previous: &Arc<Live>) -> Option<Arc<Live>> {
        let (phase, _) = self
            .changed
            .wait_timeout_while(self.phase.lock().unwrap(), CONNECT, |state| {
                matches!(state, Phase::Connecting)
                    || matches!(state, Phase::Ready(now) if Arc::ptr_eq(previous, now))
            })
            .unwrap();
        match &*phase {
            Phase::Ready(live) if !Arc::ptr_eq(previous, live) => Some(live.clone()),
            _ => None,
        }
    }
}

fn operation(method: &str, target: &str) -> Option<u64> {
    let path = target.split('?').next()?;
    if matches!(method, "GET" | "HEAD" | "PUT")
        || method == "POST"
            && matches!(
                path,
                "api/native/v1/audio/settings"
                    | "api/native/v1/radeon/settings"
                    | "api/native/v1/session/auto-rate-check"
            )
    {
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

/// GET alone is not a safety guarantee. Even legacy launch and quit are GETs. Only these
/// exact reads can fall back after dispatch. A refusal from the PC is always final.
fn read_only(method: &str, target: &str) -> bool {
    method == "GET"
        && matches!(
            target.split('?').next().unwrap_or_default(),
            "api/native/v1/session"
                | "api/native/v1/session/guests"
                | "api/native/v1/session/displays"
                | "api/native/v1/audio"
                | "api/native/v1/capabilities"
                | "api/native/v1/library"
                | "api/abr/capabilities"
                | "api/hardware-metrics"
                | "api/network-path"
                | "internet-play/v1"
        )
}

impl Pages {
    /// None for no page. A pending handshake and an expired page both use HTTPS.
    pub fn connected(&self) -> Option<bool> {
        let pages = self.0.lock().unwrap();
        let phase = pages.as_ref()?.link.phase.lock().unwrap();
        Some(matches!(*phase, Phase::Ready(_)))
    }
}

impl Transport for Pages {
    fn status(
        &self,
        peer: &nightjar_engine::http::page::Peer,
    ) -> Option<nightjar_engine::http::ServerInfo> {
        let pages = self.0.lock().unwrap();
        let page = pages.as_ref().filter(|p| *p.target == *peer)?;
        let phase = page.link.phase.lock().unwrap();
        let Phase::Ready(live) = &*phase else {
            return None;
        };
        live.push.status(peer.base)
    }

    fn send(&self, call: Call<'_>) -> Option<Result<Response, Error>> {
        let link = {
            let pages = self.0.lock().unwrap();
            let page = pages.as_ref().filter(|p| *p.target == call.peer)?;
            page.link.clone()
        };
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
        let request = call.request;
        let budget = request.timeouts.read?;
        let deadline = Instant::now() + budget;
        // Opening the page starts the handshake in the background. Until it
        // finishes, even a black-holed UDP port must add no wait to HTTPS.
        let live = match &*link.phase.lock().unwrap() {
            Phase::Ready(live) => live.clone(),
            _ => return None,
        };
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
        let safe = read_only(call.method, request.target);
        let outgoing = Request {
            method: method::ROUTE,
            operation: operation(call.method, request.target)?,
            json: route.encode()?.into_bytes(),
            body: call.body.map_or_else(Vec::new, |b| b.bytes.to_vec()),
        };
        let id = outgoing.operation;
        let limit = request.body_limit;
        let (tx, rx) = mpsc::sync_channel(1);
        let connection = live.connection.clone();
        let task = live.runtime.spawn(async move {
            let answer = connection
                .request(&outgoing, limit)
                .await
                .and_then(response);
            let _ = tx.send(answer);
        });
        match receive(rx, deadline, call.cancel) {
            Ok(reply) => Some(Ok(reply)),
            Err(Error::Cancelled) => {
                task.abort();
                Some(Err(Error::Cancelled))
            }
            Err(_) => {
                task.abort();
                live.connection.close(close::AGAIN);
                if safe {
                    return None;
                }
                // A failed exchange can still have changed the PC. Ask only for its
                // result, never submit the ROUTE again, including after a 404.
                if id != 0
                    && let Some(next) = link.replacement(&live)
                {
                    return Some(Err(recover(
                        &next,
                        live.run,
                        id,
                        call.cancel,
                        call.peer.get_target(refresh_path(request.target)),
                    )));
                }
                Some(Err(unknown()))
            }
        }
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
        match rx.recv_timeout(left.min(Duration::from_millis(50))) {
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

// Do not leak a retryable IO kind to a caller that can try another address.
fn unknown() -> Error {
    Error::Io(io::Error::other("native operation outcome unknown"))
}

/// Use only known reads, never the action's own URL, token or body.
fn refresh_path(target: &str) -> &'static str {
    let path = target.split('?').next().unwrap_or_default();
    match path.strip_prefix("api/native/v1/") {
        Some(p) if p.starts_with("library/") => "/api/native/v1/library",
        Some(p) if p.starts_with("pairing/") => "/api/native/v1/pairing/requests",
        Some(p) if p.starts_with("session/guests/") => "/api/native/v1/session/guests",
        Some("session/displays/switch") => "/api/native/v1/session/displays",
        Some("update/install") => "/api/native/v1/update",
        _ => "/api/native/v1/session",
    }
}

fn recover(live: &Live, run: [u8; 16], operation: u64, cancel: &Cancel, target: String) -> Error {
    let (tx, rx) = mpsc::sync_channel(1);
    let same_run = run == live.run;
    let conn = live.connection.clone();
    let task = live.runtime.spawn(async move {
        let status = if same_run {
            // Reserve part of the recovery budget for a state read even on repeated 202s.
            tokio::time::timeout(CONNECT / 2, outcome(&conn, operation))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if status.is_none() {
            // The refresh deliberately has no operation id. Never reuse the old id
            // against a PC with a new run id.
            let limit = if target.starts_with("/api/native/v1/library?") {
                16 << 20
            } else {
                1 << 20
            };
            let request = RouteRequest {
                verb: "GET".into(),
                target,
                ..Default::default()
            };
            if let Some(json) = request.encode() {
                let read = Request {
                    method: method::ROUTE,
                    json: json.into_bytes(),
                    ..Default::default()
                };
                let _ = conn.request(&read, limit).await;
            }
        }
        let _ = tx.send(Ok(status));
    });
    let result = receive(rx, Instant::now() + CONNECT, cancel);
    task.abort();
    match result {
        // OPERATION knows the status, but never invent a typed body for a successful change.
        Ok(Some(code)) => Error::Status {
            code: i32::from(code),
            message: "native operation finished without its response body".into(),
        },
        Err(Error::Cancelled) => Error::Cancelled,
        _ => unknown(),
    }
}

async fn outcome(conn: &Connection, operation: u64) -> Option<u16> {
    let check = Request {
        method: method::OPERATION,
        operation,
        json: b"{}".to_vec(),
        body: Vec::new(),
    };
    loop {
        let answer = conn.request(&check, 0).await.ok()?;
        match answer.status {
            202 => tokio::time::sleep(Duration::from_millis(250)).await,
            200 => {
                let value: serde_json::Value = serde_json::from_slice(&answer.json).ok()?;
                let code = u16::try_from(value["status"].as_u64()?).ok()?;
                return (100..=599).contains(&code).then_some(code);
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_operation_numbers_are_unique_and_not_a_license_to_replay() {
        let mut ids = std::collections::BTreeSet::new();
        for path in [
            "session/end",
            "session/quit-game",
            "session/continue-here",
            "session/suspend",
            "session/resume",
            "power",
            "update/install",
            "pairing/approve",
            "pairing/deny",
            "session/guests",
            "usb/attach",
            "library/add",
            "future",
        ] {
            let path = format!("api/native/v1/{path}?uniqueid=1");
            for method in ["POST", "DELETE"] {
                let id = operation(method, &path).unwrap();
                assert_ne!(id, 0);
                assert!(ids.insert(id));
                assert!(!read_only(method, &path));
            }
        }
        for path in [
            "audio/settings",
            "radeon/settings",
            "session/auto-rate-check",
        ] {
            let path = format!("api/native/v1/{path}?uniqueid=1");
            assert_eq!(operation("POST", &path), Some(0));
            assert!(!read_only("POST", &path));
        }
        for verb in ["GET", "HEAD", "PUT"] {
            assert_eq!(operation(verb, "api/native/v1/session"), Some(0));
        }
        assert!(!read_only("GET", "launch"));
        assert!(!read_only("GET", "api/native/v1/future"));
    }
}
