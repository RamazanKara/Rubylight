//! One result channel per accepted operation in a host run. No history lock is
//! held while waiting for the target, its handler, or another sender's result.
use crate::{device::Device, pairing::json_answer, route};
use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use butterpollo_stream::tls::ConnectionEnd;
use rubylight_native::{Answer, Request, wire::route::RouteRequest};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, watch};

type Hash = [u8; 32];
const TTL: Duration = Duration::from_secs(120);
const KEEP: usize = 64;

struct Finished {
    at: Instant,
    answer: Option<Answer>,
}

struct Saved {
    id: u64,
    call: Hash,
    grant: Hash,
    // None while running. A completed entry without an answer is still a taken id.
    result: watch::Receiver<Option<Finished>>,
}

#[derive(Default)]
pub(super) struct Operations {
    devices: Mutex<HashMap<Hash, VecDeque<Saved>>>,
    targets: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    #[cfg(test)]
    pub grant_checks: std::sync::atomic::AtomicUsize,
}

struct Running(watch::Sender<Option<Finished>>);

impl Drop for Running {
    fn drop(&mut self) {
        if self.0.borrow().is_none() {
            self.0.send_replace(Some(Finished {
                at: Instant::now(),
                answer: None,
            }));
        }
    }
}

enum Action {
    Run(Running),
    Wait(watch::Receiver<Option<Finished>>),
    Refuse(StatusCode),
}

pub(super) fn device_key(device: &Device) -> Result<Hash> {
    let der = device
        .peer
        .certificate
        .as_deref()
        .context("missing proof")?;
    Ok(Sha256::digest(der).into())
}

pub(super) fn grant(device: &Device) -> Result<Hash> {
    grant_with(device, false)
}

pub(super) fn file_grant(device: &Device) -> Result<Hash> {
    grant_with(device, true)
}

fn grant_with(device: &Device, file: bool) -> Result<Hash> {
    ensure!(device.authorized());
    let peer = device.peer();
    let mut client = butterpollo_web::native_api::caller(&device.service.h, &peer)
        .map_err(|_| anyhow::anyhow!("device revoked"))?;
    // Starting the media worker updates presence. It changes no right.
    client.extra.remove("last_seen");
    #[cfg(test)]
    device
        .service
        .operations
        .grant_checks
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (reach, outside_home) = crate::device::peer_strictness(peer.local, peer.peer);
    let reach = match reach {
        butterpollo_stream::network::Reach::Pc => 0u8,
        butterpollo_stream::network::Reach::Lan => 1u8,
        butterpollo_stream::network::Reach::Wan => 2u8,
    };
    let config = device.service.h.config.read().unwrap();
    let caller = (client, device.peer.second_screen, reach, outside_home);
    let bytes = if file {
        // Changes to unrelated encoder, display or UI options do not
        // revoke a running transfer. Keep the operation cache independent.
        let access = [
            "file_transfer",
            "file_transfer_dir",
            "file_transfer_max_mb",
            "shared_folders",
            "clipboard_image",
            "clipboard_image_max_mb",
            "dvr_enabled",
            "dvr_directory",
            "background_mode",
            "workstation_enabled",
        ]
        .map(|key| config.values.get(key));
        serde_json::to_vec(&(caller, access))?
    } else {
        serde_json::to_vec(&(caller, &config.values))?
    };
    Ok(Sha256::digest(bytes).into())
}

fn prune(saved: &mut VecDeque<Saved>) {
    saved.retain(|s| {
        s.result
            .borrow()
            .as_ref()
            .is_none_or(|f| f.at.elapsed() < TTL)
    });
    // Completion order may differ from arrival order. Never discard an in-flight call.
    let mut done: Vec<_> = saved
        .iter()
        .filter_map(|s| Some((s.result.borrow().as_ref()?.at, s.id)))
        .collect();
    if done.len() > KEEP {
        done.sort_unstable();
        let expired = &done[..done.len() - KEEP];
        saved.retain(|s| !expired.iter().any(|(_, id)| *id == s.id));
    }
}

impl Operations {
    fn start(&self, key: Hash, grant: Hash, id: u64, call: Hash) -> Action {
        let mut devices = self.devices.lock().unwrap();
        devices.retain(|_, saved| {
            prune(saved);
            !saved.is_empty()
        });
        let saved = devices.entry(key).or_default();
        if let Some(old) = saved.iter().find(|s| s.id == id) {
            if old.grant != grant {
                return Action::Refuse(StatusCode::FORBIDDEN);
            }
            if old.call != call {
                return Action::Refuse(StatusCode::CONFLICT);
            }
            return Action::Wait(old.result.clone());
        }
        if saved.iter().filter(|s| s.result.borrow().is_none()).count() >= KEEP {
            return Action::Refuse(StatusCode::TOO_MANY_REQUESTS);
        }
        let (sender, result) = watch::channel(None);
        saved.push_back(Saved {
            id,
            call,
            grant,
            result,
        });
        Action::Run(Running(sender))
    }

    pub fn is_empty(&self) -> bool {
        self.devices.lock().unwrap().is_empty()
    }

    pub fn retain(&self, live: &std::collections::HashSet<Hash>) {
        self.devices.lock().unwrap().retain(|key, saved| {
            prune(saved);
            live.contains(key) && !saved.is_empty()
        });
    }

    pub async fn status(&self, device: &Device, request: &Request) -> Result<Answer> {
        if request.operation == 0 {
            return Ok(json_answer(400, json!({})));
        }
        let key = device_key(device)?;
        let before = grant(device)?;
        let mut result = {
            let mut devices = self.devices.lock().unwrap();
            let old = devices.get_mut(&key).and_then(|saved| {
                prune(saved);
                saved.iter().find(|s| s.id == request.operation)
            });
            let Some(old) = old else {
                return Ok(json_answer(404, json!({})));
            };
            if old.grant != before {
                return Ok(json_answer(403, json!({})));
            }
            old.result.clone()
        };
        // A reconnect can beat the handler. Give typed writes a chance to return
        // their body without holding the shared history lock or replaying the write.
        let _ =
            tokio::time::timeout(Duration::from_secs(2), result.wait_for(Option::is_some)).await;
        if grant(device)? != before {
            return Ok(json_answer(403, json!({})));
        }
        Ok(match result.borrow().as_ref() {
            None => json_answer(202, json!({})),
            Some(Finished { answer: None, .. }) => json_answer(410, json!({})),
            Some(Finished {
                answer: Some(answer),
                ..
            }) => {
                let mut meta: serde_json::Value = serde_json::from_slice(&answer.json)?;
                meta["status"] = json!(answer.status);
                meta["bytes"] = json!(answer.body.len());
                let mut recovered = json_answer(200, meta);
                recovered.body.clone_from(&answer.body);
                recovered
            }
        })
    }

    fn target(&self, path: &str) -> Arc<AsyncMutex<()>> {
        let mut targets = self.targets.lock().unwrap();
        targets.retain(|_, lock| lock.strong_count() != 0);
        if let Some(active) = targets.get(path).and_then(Weak::upgrade) {
            return active;
        }
        let lock = Arc::new(AsyncMutex::new(()));
        targets.insert(path.into(), Arc::downgrade(&lock));
        lock
    }

    pub async fn dispatch(
        &self,
        device: &Device,
        request: Request,
        end: ConnectionEnd,
    ) -> Result<Answer> {
        let target = if crate::launch::handles(request.method) {
            // Chase a slow launch only for the same device. The host still owns
            // the global launch turn, and another device can stop immediately.
            format!("stream/{:?}", device_key(device)?)
        } else {
            let meta = RouteRequest::decode(&request.json)
                .map_err(|code| anyhow::anyhow!("invalid route ({code})"))?;
            // The report has its own resumable cursor. Never cache a handle or
            // replay a pre-revocation result after discard or expiry.
            if matches!(meta.verb.as_str(), "GET" | "HEAD")
                || meta
                    .target
                    .split('?')
                    .next()
                    .is_some_and(|p| p.trim_start_matches('/') == "api/native/v1/stream/timing")
            {
                if meta.verb == "POST" && request.operation == 0 {
                    return Ok(route::refuse(StatusCode::BAD_REQUEST));
                }
                return route::dispatch(device, request, end).await;
            }
            meta.target.split('?').next().unwrap_or_default().into()
        };
        if request.operation == 0 {
            return Ok(route::refuse(StatusCode::BAD_REQUEST));
        }
        let before = grant(device)?;
        // Hash the full encoded route including its conditions. Equal bodies
        // decided against different revisions are different operations.
        let call = Sha256::new()
            .chain_update(request.method.to_le_bytes())
            .chain_update((request.json.len() as u64).to_le_bytes())
            .chain_update(&request.json)
            .chain_update(&request.body)
            .finalize()
            .into();
        let running = match self.start(device_key(device)?, before, request.operation, call) {
            Action::Refuse(code) => return Ok(route::refuse(code)),
            Action::Wait(mut rx) => {
                let _ = rx.wait_for(Option::is_some).await;
                if grant(device)? != before {
                    return Ok(route::refuse(StatusCode::FORBIDDEN));
                }
                return Ok(rx
                    .borrow()
                    .as_ref()
                    .and_then(|f| f.answer.clone())
                    .unwrap_or_else(|| route::refuse(StatusCode::GONE)));
            }
            Action::Run(running) => running,
        };
        let _target = self.target(&target).lock_owned().await;
        if grant(device)? != before {
            return Ok(route::refuse(StatusCode::FORBIDDEN));
        }
        let answer = if crate::launch::handles(request.method) {
            crate::launch::dispatch(device, request).await?
        } else {
            route::dispatch(device, request, end).await?
        };
        if grant(device)? != before {
            return Ok(route::refuse(StatusCode::FORBIDDEN));
        }
        running.0.send_replace(Some(Finished {
            at: Instant::now(),
            answer: (answer.body.len() <= 256 << 10).then(|| answer.clone()),
        }));
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_expires_after_two_minutes_or_64_results_without_losing_running_ids() {
        let ops = Operations::default();
        let key = [1; 32];
        let begin = |id| ops.start(key, [2; 32], id, [3; 32]);
        let Action::Run(_active) = begin(1) else {
            panic!()
        };
        for id in 2..=67 {
            let Action::Run(done) = begin(id) else {
                panic!()
            };
            // Distinct times, including on clocks with a coarse tick.
            done.0.send_replace(Some(Finished {
                at: Instant::now() - Duration::from_secs(68 - id),
                answer: None,
            }));
        }
        assert!(matches!(begin(1), Action::Wait(_)));
        let mut devices = ops.devices.lock().unwrap();
        let saved = devices.get_mut(&key).unwrap();
        assert_eq!(saved.len(), 65);
        assert_eq!(saved[1].id, 4);
        let (sender, result) = watch::channel(None);
        sender.send_replace(Some(Finished {
            at: Instant::now() - TTL,
            answer: None,
        }));
        saved[1].result = result;
        prune(saved);
        assert_eq!(saved.len(), 64);
        assert_eq!(saved[0].id, 1);
        assert_eq!(saved[1].id, 5);
    }
}
