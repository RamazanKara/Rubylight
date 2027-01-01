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
    push::{self, Subscribe, Subscribed},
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
    sync::{Arc, Mutex},
};
use tokio::{task::JoinHandle, time::timeout};

pub(super) type Revisions = Arc<Mutex<BTreeMap<u16, u64>>>;

const WANTED: [u16; 5] = [SESSION, GUESTS, DISPLAYS, AUDIO, HOST];

#[derive(Default)]
struct Slot {
    revision: Option<u64>,
    body: Option<Vec<u8>>,
    fetching: Option<JoinHandle<()>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(task) = self.fetching.take() {
            task.abort();
        }
    }
}

#[derive(Default)]
pub(super) struct Push(Mutex<BTreeMap<u16, Slot>>);

impl Push {
    pub fn status(&self, port: u16) -> Option<ServerInfo> {
        let slots = self.0.lock().unwrap();
        let body = slots.get(&HOST)?.body.as_deref()?;
        ServerInfo::parse(std::str::from_utf8(body).ok()?, port).ok()
    }

    pub fn get(&self, target: &str, limit: usize) -> Option<Response> {
        // Only the unfiltered form. A call's own query is always before uniqueid.
        let (path, _) = target.split_once("?uniqueid=")?;
        let &(id, _) = push::RESOURCES
            .iter()
            .find(|(_, url)| url.strip_prefix('/') == Some(path))?;
        let slots = self.0.lock().unwrap();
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
        self.0.lock().unwrap().clear();
    }

    async fn subscribe(
        self: &Arc<Self>,
        conn: &Connection,
        peer: &Peer,
        revisions: &Revisions,
    ) -> Option<()> {
        let subscribe = Request {
            method: method::SUBSCRIBE,
            json: serde_json::to_vec(&Subscribe {
                resources: WANTED.to_vec(),
            })
            .ok()?,
            ..Default::default()
        };
        let reply = timeout(READ_TIMEOUT, conn.request(&subscribe, 0))
            .await
            .ok()?
            .ok()?;
        if reply.status != 200 {
            return None;
        }
        let reply: Subscribed = serde_json::from_slice(&reply.json).ok()?;
        {
            let mut slots = self.0.lock().unwrap();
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
        let mut state = conn.accept().await.ok()?;
        if state.kind() != stream::STATE {
            state.reset(close::UNKNOWN_STREAM);
            return None;
        }
        let mut buf = Vec::new();
        loop {
            let change = State::decode(state.read_record(&mut buf).await.ok()?)?;
            let mut slots = self.0.lock().unwrap();
            match change {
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
                    *slot = Slot::default();
                    slot.revision = Some(revision);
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
                                    && let Some(slot) = slots.0.lock().unwrap().get_mut(&resource)
                                    && slot.revision == Some(revision)
                                {
                                    slot.body = body;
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
    let request = Request {
        method: method::ROUTE,
        json: get.encode()?.into_bytes(),
        ..Default::default()
    };
    let limit = if resource == HOST {
        MAX_XML_RESPONSE_BYTES
    } else {
        1 << 20
    };
    let answer = timeout(READ_TIMEOUT, conn.request(&request, limit))
        .await
        .ok()?
        .ok()?;
    let reply = response(answer).ok()?;
    (reply.status == 200 && valid(resource, &reply.body, port)).then_some(reply.body)
}
