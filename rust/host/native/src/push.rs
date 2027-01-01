//! A subscription publishes the same projection as the device's GET. Never queue
//! snapshots behind a writer. Read the device grant again at publication.
use crate::{device::Device, operations::grant, pairing::json_answer};
use anyhow::{Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use butterpollo_stream::tls::ConnectionEnd;
use rubylight_native::{
    Answer, Request as Call, Stream,
    push::{Refused, Subscribe, Subscribed, path},
    wire::{
        record::{self, State, reason, resource},
        stream::{self, method},
    },
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval, timeout},
};
use tower::ServiceExt;

type Hash = [u8; 32];
type Revisions = HashMap<(Hash, u16), (Hash, u64)>;
#[derive(Default)]
pub(super) struct Versions(Mutex<Revisions>);

impl Versions {
    fn number(&self, device: Hash, id: u16, body: &[u8]) -> u64 {
        let now = Sha256::digest(body).into();
        let mut versions = self.0.lock().unwrap();
        let (previous, number) = versions.entry((device, id)).or_insert((now, 1));
        if *previous != now {
            *previous = now;
            *number += 1;
        }
        *number
    }
}

struct Snapshot {
    grant: Hash,
    revision: u64,
    bytes: Vec<u8>,
}

async fn snapshot(device: &Device, id: u16) -> Result<Snapshot, u16> {
    let target = path(id).ok_or(reason::UNKNOWN)?;
    let before = grant(device).map_err(|_| reason::NO_RIGHT)?;
    let req = Request::get(target)
        .extension(device.peer.clone())
        .extension(ConnectionEnd::default())
        .body(Body::empty())
        .unwrap();
    let response = device.service.router.clone().oneshot(req).await.unwrap();
    if !response.status().is_success() {
        return Err(reason::NO_RIGHT);
    }
    let body = to_bytes(response.into_body(), 1 << 20)
        .await
        .map_err(|_| reason::SIZE)?;
    if grant(device).ok() != Some(before) {
        return Err(reason::NO_RIGHT);
    }
    let key = Sha256::digest(device.peer.certificate.as_deref().ok_or(reason::NO_RIGHT)?).into();
    let revision = device.service.versions.number(key, id, &body);
    let mut bytes = vec![];
    let change = |flags, json| State::Changed {
        resource: id,
        revision,
        flags,
        json,
    };
    if id == resource::HOST
        || body.len() > record::MAX_STATE
        || !change(0, &body).encode_into(&mut bytes)
    {
        change(record::FETCH, &[]).encode_into(&mut bytes);
    }
    Ok(Snapshot {
        grant: before,
        revision,
        bytes,
    })
}

struct Watching {
    last: Snapshot,
    checked: Instant,
    pending: bool,
}

fn period(resource: u16) -> Duration {
    if resource == resource::HOST {
        Duration::from_secs(1)
    } else {
        Duration::from_millis(250)
    }
}

pub(super) type Command = (Stream, Call);
type Watches = BTreeMap<u16, Watching>;

async fn change(device: &Device, active: &mut Watches, command: Command) -> Result<()> {
    let (stream, call) = command;
    let Ok(Subscribe { resources }) = serde_json::from_slice::<Subscribe>(&call.json) else {
        stream
            .answer(call.method, &json_answer(400, json!({})))
            .await?;
        return Ok(());
    };
    // A reply is larger than a list of numbers. Bound it before considering any changes.
    if resources.len() > 256 {
        stream
            .answer(call.method, &json_answer(413, json!({})))
            .await?;
        return Ok(());
    }
    let mut reply = Subscribed::default();
    let mut seen = std::collections::BTreeSet::new();
    for id in resources {
        if !seen.insert(id) {
            continue;
        }
        if path(id).is_none() {
            reply.refused.push(Refused {
                resource: id,
                reason: reason::UNKNOWN,
            });
            continue;
        }
        if call.method == method::UNSUBSCRIBE {
            active.remove(&id);
        } else if let Some(watch) = active.get_mut(&id)
            && watch.checked.elapsed() < period(id)
            && grant(device)? == watch.last.grant
        {
            watch.pending = true;
        } else {
            match snapshot(device, id).await {
                Ok(last) => {
                    active.insert(
                        id,
                        Watching {
                            last,
                            checked: Instant::now(),
                            pending: true,
                        },
                    );
                }
                Err(reason) => {
                    reply.refused.push(Refused {
                        resource: id,
                        reason,
                    });
                    continue;
                }
            }
        }
        reply.accepted.push(id);
    }
    let answer = Answer {
        status: 200,
        json: serde_json::to_vec(&reply)?,
        body: vec![],
    };
    stream.answer(call.method, &answer).await?;
    Ok(())
}

async fn publish(device: &Device, state: &mut Stream, active: &mut Watches) -> Result<()> {
    let mut ended = Vec::new();
    for (&id, watch) in active.iter_mut() {
        // A sample may already have waited behind a different resource. On a
        // change of grant only a new GET can decide whether this watch survives.
        if watch.checked.elapsed() >= period(id) || grant(device)? != watch.last.grant {
            match snapshot(device, id).await {
                Ok(next) => {
                    watch.pending |= next.revision != watch.last.revision;
                    watch.last = next;
                    watch.checked = Instant::now();
                }
                Err(reason) => {
                    let mut end = vec![];
                    ensure!(
                        State::SubscriptionEnded {
                            resource: id,
                            reason
                        }
                        .encode_into(&mut end)
                    );
                    state.write_record(&end).await?;
                    ended.push(id);
                    continue;
                }
            }
        }
        if watch.pending {
            ensure!(grant(device)? == watch.last.grant);
            state.write_record(&watch.last.bytes).await?;
            watch.pending = false;
        }
    }
    for id in ended {
        active.remove(&id);
    }
    Ok(())
}

pub(super) async fn serve(device: &Device, mut commands: mpsc::Receiver<Command>) -> Result<()> {
    let mut active = Watches::new();
    let mut state = None;
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            command=commands.recv()=>{
                let Some(command)=command else{return Ok(())};
                change(device,&mut active,command).await?;
            }
            _=tick.tick(),if !active.is_empty()=>{}
        }
        if active.is_empty() {
            continue;
        }
        if state.is_none() {
            state = Some(device.connection.open(stream::STATE).await?)
        }
        if let Some(state) = state.as_mut() {
            timeout(Duration::from_secs(10), publish(device, state, &mut active)).await??;
        }
    }
}
