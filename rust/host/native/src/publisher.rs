//! One shared inventory per display change and one GET projection per caller and resource.
//! Each refresh is single-flight. Never hold a synchronous lock while calling a handler.
use crate::{
    Service,
    device::Device,
    operations::{device_key, grant},
};
use axum::{
    body::{Body, HttpBody},
    http::Request,
};
use butterpollo_session::state::Client;
use butterpollo_stream::{invites, tls::ConnectionEnd};
use butterpollo_web::native_api::DisplayInventory;
use rubylight_native::{
    push::path,
    wire::record::{self, State, reason, resource},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::{Instant, MissedTickBehavior, interval},
};
use tower::ServiceExt;

type Hash = [u8; 32];
type Key = (Hash, bool, u16);
type Entry = Arc<AsyncMutex<Option<Arc<Snapshot>>>>;

pub(super) struct Snapshot {
    pub grant: Hash,
    pub revision: u64,
    pub bytes: Vec<u8>,
    hash: Hash,
    generation: u64,
    address: (IpAddr, IpAddr),
}

#[derive(Clone, Default)]
pub(super) struct Generation {
    revisions: [u64; 8],
    displays: DisplayInventory,
}

pub(super) struct Publisher {
    cache: Mutex<HashMap<Key, Entry>>,
    updates: watch::Sender<Generation>,
    #[cfg(test)]
    pub pairing_rebuilds: std::sync::atomic::AtomicUsize,
}

impl Default for Publisher {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
            updates: watch::channel(Generation::default()).0,
            #[cfg(test)]
            pairing_rebuilds: Default::default(),
        }
    }
}

impl Publisher {
    pub fn subscribe(&self) -> watch::Receiver<Generation> {
        self.updates.subscribe()
    }

    fn refresh(&self, before: [u64; 8], now: [u64; 8], safety: bool) {
        self.updates.send_modify(|g| {
            let session = before[resource::SESSION as usize] != now[resource::SESSION as usize];
            for (i, counter) in g.revisions.iter_mut().enumerate() {
                if safety || session || before[i] != now[i] {
                    *counter = counter.wrapping_add(1);
                }
            }
            if safety || before[resource::DISPLAYS as usize] != now[resource::DISPLAYS as usize] {
                g.displays = DisplayInventory::default();
            }
        });
    }

    pub async fn snapshot(&self, device: &Device, id: u16) -> Result<Arc<Snapshot>, u16> {
        let path = path(id).ok_or(reason::UNKNOWN)?;
        let screen = device.peer.second_screen;
        let key = (
            device_key(device).map_err(|_| reason::NO_RIGHT)?,
            screen,
            id,
        );
        let entry = self.cache.lock().unwrap().entry(key).or_default().clone();
        let mut saved = entry.lock().await;
        let before = grant(device).map_err(|_| reason::NO_RIGHT)?;
        let address = (device.peer.local.ip(), device.peer.peer.ip());
        let current = self.updates.borrow().clone();
        let generation = current.revisions[id as usize];
        if let Some(old) = &*saved
            && old.generation == generation
            && old.grant == before
            && old.address == address
        {
            return Ok(old.clone());
        }
        let target = if screen {
            format!("{path}?rlSecondScreen=1")
        } else {
            path.to_owned()
        };
        let req = Request::get(target)
            .extension(device.peer.clone())
            .extension(ConnectionEnd::default())
            .extension(current.displays)
            .body(Body::empty())
            .unwrap();
        let response = device.service.router.clone().oneshot(req).await.unwrap();
        if !response.status().is_success() {
            return Err(reason::NO_RIGHT);
        }
        // Keep only what could fit in one record. Hash the entire reply, including
        // a FETCH body, so changes to a large resource also advance its revision.
        let mut body = response.into_body();
        let mut hash = Sha256::new();
        let mut json = Vec::new();
        let mut fetch = id == resource::HOST;
        while let Some(frame) =
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
        {
            if let Ok(data) = frame.map_err(|_| reason::SIZE)?.into_data() {
                hash.update(&data);
                fetch |= data.len() > record::MAX_STATE - json.len();
                if !fetch {
                    json.extend_from_slice(&data);
                }
            }
        }
        if grant(device).ok() != Some(before) {
            return Err(reason::NO_RIGHT);
        }
        let hash: Hash = hash.finalize().into();
        let revision = saved
            .as_ref()
            .map_or(1, |old| old.revision + u64::from(old.hash != hash));
        let change = |flags, json| State::Changed {
            resource: id,
            flags,
            revision,
            json,
        };
        let mut bytes = vec![];
        if fetch || !change(0, &json).encode_into(&mut bytes) {
            change(record::FETCH, &[]).encode_into(&mut bytes);
        }
        let result = Arc::new(Snapshot {
            grant: before,
            revision,
            bytes,
            hash,
            generation,
            address,
        });
        *saved = Some(result.clone());
        Ok(result)
    }
}

/// Compare the live records once for the whole host. A permission change or an
/// invite expiring matters even when the certificate itself stayed the same.
#[derive(Default)]
struct Pairings {
    clients: Vec<Client>,
    keys: HashSet<Hash>,
}

impl Pairings {
    fn update(&mut self, clients: &[Client]) -> bool {
        let live = clients
            .iter()
            .filter(|c| c.enabled && c.perm != 0 && !invites::invited_expired(c));
        if live.clone().eq(&self.clients) {
            return false;
        }
        self.clients = live.cloned().collect();
        self.keys = self
            .clients
            .iter()
            .filter_map(|c| c.der().ok().map(|der| Sha256::digest(der).into()))
            .collect();
        true
    }
}

/// One cheap host-wide read of the notification counters. The safety refresh
/// covers missed Windows messages, including hosts with no tray window.
pub(super) async fn maintain(service: Arc<Service>) {
    let mut previous = service.h.page_revisions();
    let mut config = service.h.config_snapshot();
    let mut pairings = Pairings::default();
    let mut safety = Instant::now();
    let mut prune = Instant::now();
    // Coalesce bursts into at most four publications per resource per second.
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        service.sessions.expire(false);
        let now = service.h.page_revisions();
        let due = safety.elapsed() >= Duration::from_secs(30);
        let cached = !service.publisher.cache.lock().unwrap().is_empty();
        let history = !service.operations.is_empty();
        let pairing_changed =
            (cached || history) && pairings.update(&service.h.paired.read().unwrap().clients);
        #[cfg(test)]
        if pairing_changed {
            service
                .publisher
                .pairing_rebuilds
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let settings_changed = cached && config.values != service.h.config.read().unwrap().values;
        if settings_changed {
            config = service.h.config_snapshot();
        }
        if due || previous != now || pairing_changed || settings_changed {
            service.publisher.refresh(previous, now, due);
            previous = now;
            if due {
                safety = Instant::now();
            }
        }
        if pairing_changed || prune.elapsed() >= Duration::from_secs(1) {
            if history {
                service.operations.retain(&pairings.keys);
            }
            if cached {
                service
                    .publisher
                    .cache
                    .lock()
                    .unwrap()
                    .retain(|(key, _, _), _| pairings.keys.contains(key));
            }
            prune = Instant::now();
        }
    }
}
