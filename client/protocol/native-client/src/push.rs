//! Whole, per-connection GET replies. Acceptance alone never suppresses a poll.
//! A FETCH runs separately so permission loss can retire its slot while it is in flight.
use super::route::response;
use nightjar_engine::http::{
    MAX_XML_RESPONSE_BYTES, READ_TIMEOUT, ServerInfo, SessionGuests,
    native_api::{audio::Audio, monitor_switch::StreamDisplaysResponse, session::Session},
    page::Peer,
    transport::Response,
};
use rubylight_native::{
    Connection, Request,
    push::{self, Subscribed, Subscription},
    wire::{
        record::{
            FETCH, State,
            resource::{AUDIO, DISPLAYS, GUESTS, HOST, SESSION},
        },
        route::RouteRequest,
        stream::{self, close, method},
    },
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{task::JoinHandle, time::timeout};

pub(super) type Revisions = Arc<Mutex<BTreeMap<u16, u64>>>;

const STALE: Duration = Duration::from_secs(5);
const HOST_REFRESH_GRACE: Duration = Duration::from_secs(2);
const WANTED: [u16; 5] = [SESSION, GUESTS, DISPLAYS, AUDIO, HOST];

#[derive(Default)]
struct Slot {
    revision: Option<u64>,
    body: Option<Vec<u8>>,
    fetching: Option<JoinHandle<()>>,
    refresh_until: Option<Instant>,
}

impl Slot {
    fn begin_revision(&mut self, resource: u16, revision: u64) {
        let mut old = std::mem::take(self);
        self.revision = Some(revision);
        // A background poll can arrive while HOST is being fetched. Keep only the
        // last complete status on this subscription. Further changes cannot extend it.
        if resource == HOST && old.body.is_some() {
            self.body = old.body.take();
            self.refresh_until = Some(
                old.refresh_until
                    .unwrap_or_else(|| Instant::now() + HOST_REFRESH_GRACE),
            );
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(task) = self.fetching.take() {
            task.abort();
        }
    }
}

pub(super) struct Push {
    slots: Mutex<BTreeMap<u16, Slot>>,
    second: bool,
    stale: AtomicBool,
}

impl Push {
    pub fn new(second: bool) -> Self {
        Self {
            slots: Mutex::default(),
            second,
            stale: AtomicBool::new(false),
        }
    }

    pub fn stale(&self) -> bool {
        self.stale.load(Ordering::Acquire)
    }

    // Only STATE activity proves the publisher is alive. QUIC acknowledgments
    // may carry on indefinitely after the publisher has stopped.
    async fn timely<T>(&self, read: impl Future<Output = std::io::Result<T>>) -> Option<T> {
        timeout(STALE, read)
            .await
            .inspect_err(|_| self.stale.store(true, Ordering::Release))
            .ok()?
            .ok()
    }

    pub fn status(&self, port: u16) -> Option<ServerInfo> {
        let slots = self.slots.lock().unwrap();
        if self.stale() {
            return None;
        }
        let slot = slots.get(&HOST)?;
        if slot.refresh_until.is_some_and(|end| Instant::now() >= end) {
            return None;
        }
        let body = slot.body.as_deref()?;
        ServerInfo::parse(std::str::from_utf8(body).ok()?, port).ok()
    }

    pub fn get(&self, target: &str, limit: usize) -> Option<Response> {
        // Only the unfiltered form. A call's own query is always before uniqueid.
        let (path, query) = target.split_once("?uniqueid=")?;
        let (_, uuid) = query.split_once("&uuid=")?;
        let suffix = uuid.split_once('&').map(|(_, tail)| tail);
        if suffix != self.second.then_some("rlSecondScreen=1") || self.stale() {
            return None;
        }
        let &(id, _) = push::RESOURCES
            .iter()
            .find(|(_, url)| url.strip_prefix('/') == Some(path))?;
        let slots = self.slots.lock().unwrap();
        let body = slots.get(&id)?.body.as_ref().filter(|b| b.len() <= limit)?;
        Some(Response {
            status: 200,
            reason: String::new(),
            content_type: Some("application/json".into()),
            headers: Vec::new(),
            body: body.clone(),
        })
    }

    pub async fn listen(self: Arc<Self>, conn: Connection, peer: Arc<Peer>, revisions: Revisions) {
        let _ = self.subscribe(&conn, &peer, &revisions).await;
        // A reset or an unknown record form ends the stream's authority over all GETs.
        self.slots.lock().unwrap().clear();
    }

    async fn subscribe(
        self: &Arc<Self>,
        conn: &Connection,
        peer: &Peer,
        revisions: &Revisions,
    ) -> Option<()> {
        let subscribe = Request {
            method: method::SUBSCRIBE,
            json: serde_json::to_vec(&Subscription {
                second_screen: self.second,
                resources: WANTED.to_vec(),
            })
            .ok()?,
            ..Default::default()
        };
        let reply = self.timely(conn.request(&subscribe, 0)).await?;
        if reply.status != 200 {
            return None;
        }
        let reply: Subscribed = serde_json::from_slice(&reply.json).ok()?;
        {
            let mut slots = self.slots.lock().unwrap();
            for id in reply.accepted {
                if !WANTED.contains(&id)
                    || reply.refused.iter().any(|r| r.resource == id)
                    || slots.insert(id, Slot::default()).is_some()
                {
                    return None;
                }
            }
            if slots.is_empty() {
                return None;
            }
        }
        let mut state = self.timely(conn.accept()).await?;
        if state.kind() != stream::STATE {
            state.reset(close::UNKNOWN_STREAM);
            return None;
        }
        let mut buf = Vec::new();
        loop {
            let change = State::decode(self.timely(state.read_record(&mut buf)).await?)?;
            let mut slots = self.slots.lock().unwrap();
            match change {
                State::Heartbeat => continue,
                State::SubscriptionEnded { resource, .. } => {
                    slots.remove(&resource);
                }
                State::Changed {
                    resource,
                    revision,
                    flags,
                    json,
                } => {
                    let Some(slot) = slots.get_mut(&resource) else {
                        continue;
                    };
                    let mut seen = revisions.lock().unwrap();
                    if seen.get(&resource).is_some_and(|last| revision < *last)
                        || slot.revision == Some(revision)
                    {
                        continue;
                    }
                    seen.insert(resource, revision);
                    drop(seen);
                    slot.begin_revision(resource, revision);
                    match flags {
                        0 if resource != HOST && valid(resource, json, peer.base) => {
                            slot.body = Some(json.to_vec());
                        }
                        FETCH if json.is_empty() => {
                            let slots = Arc::downgrade(self);
                            let conn = conn.clone();
                            let port = peer.base;
                            let target = peer.get_target(push::path(resource)?);
                            slot.fetching = Some(tokio::spawn(async move {
                                let body = fetch(&conn, target, resource, port).await;
                                if let Some(slots) = slots.upgrade()
                                    && let Some(slot) =
                                        slots.slots.lock().unwrap().get_mut(&resource)
                                    && slot.revision == Some(revision)
                                {
                                    slot.body = body;
                                    slot.refresh_until = None;
                                }
                            }));
                        }
                        _ => return None,
                    }
                }
                _ => continue,
            }
        }
    }
}

fn valid(resource: u16, body: &[u8], port: u16) -> bool {
    match resource {
        SESSION => serde_json::from_slice::<Session>(body).is_ok(),
        GUESTS => serde_json::from_slice::<SessionGuests>(body).is_ok(),
        DISPLAYS => serde_json::from_slice::<StreamDisplaysResponse>(body).is_ok(),
        AUDIO => serde_json::from_slice::<Audio>(body).is_ok(),
        HOST => std::str::from_utf8(body)
            .ok()
            .and_then(|s| ServerInfo::parse(s, port).ok())
            .is_some_and(|s| s.paired),
        _ => false,
    }
}

async fn fetch(conn: &Connection, target: String, resource: u16, port: u16) -> Option<Vec<u8>> {
    let get = RouteRequest {
        verb: "GET".into(),
        target,
        ..Default::default()
    };
    let limit = rubylight_native::routes::lookup("GET", &get.target)?.reply_limit;
    let request = Request {
        method: method::ROUTE,
        json: get.encode().ok()?.into_bytes(),
        ..Default::default()
    };
    let limit = if resource == HOST {
        limit.min(MAX_XML_RESPONSE_BYTES)
    } else {
        limit
    };
    let answer = timeout(READ_TIMEOUT, conn.request(&request, limit))
        .await
        .ok()?
        .ok()?;
    let reply = response(answer).ok()?;
    (reply.status == 200 && valid(resource, &reply.body, port)).then_some(reply.body)
}

#[test]
fn repeated_host_changes_cannot_extend_an_expired_status() {
    let push = Push::new(false);
    let mut slots = push.slots.lock().unwrap();
    let host = slots.entry(HOST).or_default();
    host.body = Some(super::tests::HOST_BODY.to_vec());
    host.begin_revision(HOST, 1);
    assert!(host.refresh_until.unwrap() <= Instant::now() + Duration::from_secs(2));
    host.refresh_until = Some(Instant::now());
    host.begin_revision(HOST, 2);
    drop(slots);
    assert!(push.status(47989).is_none());
}
