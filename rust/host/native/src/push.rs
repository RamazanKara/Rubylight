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
use std::{collections::BTreeMap, sync::Arc, time::Duration};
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

async fn change(device: &mut Device, active: &mut Watches, command: Command) -> Result<()> {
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
    if !active.is_empty() && second_screen != device.peer.second_screen {
        stream
            .answer(call.method, &json_answer(403, json!({})))
            .await?;
        return Ok(());
    }
    device.peer.second_screen = second_screen;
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
        } else {
            match device.service.publisher.snapshot(device, id).await {
                Ok(last) => {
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
    let current = grant(device)?;
    let mut ended = Vec::new();
    for (&id, watch) in active.iter_mut() {
        // A sample may already have waited behind a different resource. On a
        // change of grant only a new GET can decide whether this watch survives.
        if changed || current != watch.last.grant {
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
    let mut state = None;
    let mut updates = device.service.publisher.subscribe();
    let mut heartbeat = Instant::now() + QUIET;
    let mut rights = tokio::time::interval(Duration::from_millis(200));
    rights.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let changed = tokio::select! {
            command=commands.recv()=>{
                let Some(command)=command else{return Ok(())};
                timeout(WAIT, change(&mut device,&mut active,command)).await??;
                false
            }
            result=updates.changed(),if !active.is_empty()=>{ result?; true }
            _=rights.tick(),if !active.is_empty()=>false,
            _=sleep_until(heartbeat),if !active.is_empty()=>false,
        };
        if active.is_empty() {
            continue;
        }
        if state.is_none() {
            state = Some(timeout(WAIT, device.connection.open(stream::STATE)).await??);
        }
        if let Some(state) = state.as_mut() {
            if timeout(WAIT, publish(&device, state, &mut active, changed)).await?? {
                heartbeat = Instant::now() + QUIET;
            } else if !active.is_empty() && Instant::now() >= heartbeat {
                let mut bytes = vec![];
                ensure!(State::Heartbeat.encode_into(&mut bytes));
                timeout(WAIT, state.write_record(&bytes)).await??;
                heartbeat = Instant::now() + QUIET;
            }
        }
    }
}
