//! A subscription publishes the same projection as the device's GET. Never queue
//! snapshots behind a writer. Read the device grant again at publication.
use crate::publisher::Snapshot;
use crate::{device::Device, operations::grant, pairing::json_answer};
use anyhow::{Result, ensure};
use rubylight_native::{
    Answer, Request as Call, Stream,
    push::{Refused, Subscribed, Subscription, path},
    wire::{
        record::{State, reason},
        stream::{self, method},
    },
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};

struct Watching {
    last: Arc<Snapshot>,
    pending: bool,
}

pub(super) type Command = (Stream, Call);
type Watches = BTreeMap<u16, Watching>;

async fn change(
    device: &mut Device,
    active: &mut Watches,
    subscribed: &mut BTreeSet<u16>,
    command: Command,
) -> Result<()> {
    let (stream, call) = command;
    let Ok(Subscription {
        resources,
        second_screen,
    }) = serde_json::from_slice::<Subscription>(&call.json)
    else {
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
    // A STATE stream belongs to one screen. Do not mix projections in it.
    if !subscribed.is_empty() && second_screen != device.peer.second_screen {
        stream
            .answer(call.method, &json_answer(403, json!({})))
            .await?;
        return Ok(());
    }
    device.peer.second_screen = second_screen;
    let mut reply = Subscribed::default();
    let mut seen = BTreeSet::new();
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
            subscribed.remove(&id);
            active.remove(&id);
        } else {
            match device.service.publisher.snapshot(device, id).await {
                Ok(last) => {
                    subscribed.insert(id);
                    active.insert(
                        id,
                        Watching {
                            last,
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

async fn publish(
    device: &Device,
    state: &mut Stream,
    active: &mut Watches,
    changed: bool,
) -> Result<bool> {
    let mut sent = false;
    let mut ended = Vec::new();
    for (&id, watch) in active.iter_mut() {
        // A sample may already have waited behind a different resource. On a
        // change of grant only a new GET can decide whether this watch survives.
        if changed {
            match device.service.publisher.snapshot(device, id).await {
                Ok(next) => {
                    watch.pending |= next.revision != watch.last.revision;
                    watch.last = next;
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
                    sent = true;
                    ended.push(id);
                    continue;
                }
            }
        }
        if watch.pending {
            ensure!(grant(device)? == watch.last.grant);
            state.write_record(&watch.last.bytes).await?;
            sent = true;
            watch.pending = false;
        }
    }
    for id in ended {
        active.remove(&id);
    }
    Ok(sent)
}

pub(super) async fn serve(device: &Device, mut commands: mpsc::Receiver<Command>) -> Result<()> {
    const WAIT: Duration = Duration::from_secs(10);
    const QUIET: Duration = Duration::from_secs(2);
    let mut device = device.clone();
    let mut active = Watches::new();
    // Losing the last resource does not unsubscribe a connected page.
    let mut subscribed = BTreeSet::new();
    let mut state = None;
    let mut updates = device.service.publisher.subscribe();
    let mut roamed = device.link.as_ref().map(|link| link.roam_watch());
    let mut last_peer = device.peer().peer;
    let mut heartbeat = Instant::now() + QUIET;
    loop {
        let changed = tokio::select! {
            update=async {
                match &device.link {
                    Some(link)=>link.next_desktop().await,
                    None=>std::future::pending().await,
                }
            }=>{
                if state.is_none(){state=Some(timeout(WAIT,device.connection.open(stream::STATE)).await??);}
                timeout(WAIT,state.as_mut().unwrap().write_record(&update)).await??;
                continue;
            }
            command=commands.recv()=>{
                let Some(command)=command else{return Ok(())};
                timeout(WAIT, change(&mut device,&mut active,&mut subscribed,command)).await??;
                if let Some(rx) = &mut roamed {
                    rx.borrow_and_update();
                }
                last_peer = device.peer().peer;
                false
            }
            result=updates.changed(),if !active.is_empty()=>{ result?; true }
            result=async {
                match &mut roamed {
                    Some(rx)=>rx.changed().await,
                    None=>std::future::pending().await,
                }
            },if !active.is_empty()=>{
                if result.is_err() {
                    roamed = None;
                    false
                } else {
                    true
                }
            }
            _=sleep_until(heartbeat),if !subscribed.is_empty()=>{
                let current = device.peer().peer;
                let moved = current != last_peer;
                last_peer = current;
                moved
            }
        };
        if changed {
            last_peer = device.peer().peer;
        }
        if subscribed.is_empty() {
            continue;
        }
        if state.is_none() {
            state = Some(timeout(WAIT, device.connection.open(stream::STATE)).await??);
        }
        if let Some(state) = state.as_mut() {
            if timeout(WAIT, publish(&device, state, &mut active, changed)).await?? {
                heartbeat = Instant::now() + QUIET;
            } else if Instant::now() >= heartbeat {
                let mut bytes = vec![];
                ensure!(State::Heartbeat.encode_into(&mut bytes));
                timeout(WAIT, state.write_record(&bytes)).await??;
                heartbeat = Instant::now() + QUIET;
            }
        }
    }
}
