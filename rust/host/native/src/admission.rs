//! Handshakes, unpaired devices and pending approvals spend separate budgets.
use butterpollo_stream::{network::peer_group, tls};
use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

pub(crate) const HANDSHAKES: usize = 64;
pub(crate) const UNPROVEN: usize = 8;
const GROUP_HANDSHAKES: usize = HANDSHAKES / 2;
const UNKNOWN: usize = 16;
const PER_GROUP: usize = 2;
pub(super) use rubylight_native::file::FILES;
const APPROVALS: usize = 4;

pub(crate) struct Limits {
    pub paired: tls::Admission,
    pub handshakes: Arc<Semaphore>,
    pub approvals: Semaphore,
    groups: Mutex<HashMap<IpAddr, Weak<Semaphore>>>,
    files: Mutex<HashMap<[u8; 32], Weak<Semaphore>>>,
    large: Mutex<HashMap<[u8; 32], Weak<Semaphore>>>,
    waiting: Mutex<VecDeque<Entry>>,
}

struct Entry {
    group: IpAddr,
    evict: oneshot::Sender<()>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            paired: tls::Admission::listener(),
            handshakes: Arc::new(Semaphore::new(HANDSHAKES)),
            approvals: Semaphore::new(APPROVALS),
            groups: Mutex::default(),
            large: Mutex::default(),
            files: Mutex::default(),
            waiting: Mutex::default(),
        }
    }
}

fn slots<K: Eq + std::hash::Hash>(
    entries: &Mutex<HashMap<K, Weak<Semaphore>>>,
    key: K,
    capacity: usize,
) -> Arc<Semaphore> {
    let mut entries = entries.lock().unwrap();
    entries.retain(|_, v| v.strong_count() > 0);
    if let Some(active) = entries.get(&key).and_then(Weak::upgrade) {
        return active;
    }
    let slots = Arc::new(Semaphore::new(capacity));
    entries.insert(key, Arc::downgrade(&slots));
    slots
}

impl Limits {
    pub fn file(&self, device: [u8; 32]) -> Option<OwnedSemaphorePermit> {
        slots(&self.files, device, FILES).try_acquire_owned().ok()
    }

    pub fn large(&self, device: [u8; 32]) -> Option<OwnedSemaphorePermit> {
        slots(&self.large, device, 1).try_acquire_owned().ok()
    }

    pub fn group(&self, peer: IpAddr) -> Arc<Semaphore> {
        slots(&self.groups, peer_group(peer), GROUP_HANDSHAKES)
    }

    pub fn needs_retry(&self, group: &Semaphore) -> bool {
        group.available_permits() <= GROUP_HANDSHAKES - UNPROVEN
            || self.handshakes.available_permits() <= HANDSHAKES / 2
    }

    /// Drop the receiver when leaving, including while waiting for an approval. A closed
    /// sender wakes the oldest idle connection, even if its peer is stalling a read.
    pub fn unknown(&self, address: IpAddr) -> oneshot::Receiver<()> {
        let group = peer_group(address);
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|entry| !entry.evict.is_closed());
        let same = waiting.iter().filter(|entry| entry.group == group).count();
        if same >= PER_GROUP {
            if let Some(i) = waiting.iter().position(|entry| entry.group == group) {
                waiting.remove(i);
            }
        } else if waiting.len() >= UNKNOWN {
            waiting.pop_front();
        }
        let (evict, exit) = oneshot::channel();
        waiting.push_back(Entry { group, evict });
        exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    #[test]
    fn one_peer_group_cannot_spend_the_other_groups_handshakes_or_reply_space() {
        let limits = Limits::default();
        let same = limits.group("::ffff:127.0.0.1".parse().unwrap());
        let other = limits.group("127.0.0.2".parse().unwrap());
        let _full = same.try_acquire_many(GROUP_HANDSHAKES as u32).unwrap();
        assert!(limits.needs_retry(&same));
        assert!(
            limits
                .group("127.0.0.1".parse().unwrap())
                .try_acquire()
                .is_err()
        );
        assert!(!limits.needs_retry(&other));
        let active = limits.large([1; 32]).unwrap();
        assert!(limits.large([1; 32]).is_none());
        assert!(limits.large([2; 32]).is_some());
        drop(active);
        assert!(limits.large([1; 32]).is_some());
    }

    #[test]
    fn separate_limits_and_oldest_idle_eviction() {
        let l = Limits::default();
        let _shakes = l.handshakes.try_acquire_many(64).unwrap();
        let _pins = l.approvals.try_acquire_many(4).unwrap();
        assert!(l.handshakes.try_acquire().is_err());
        assert!(l.approvals.try_acquire().is_err());
        let ip = |n| IpAddr::V4(Ipv4Addr::new(127, 0, 0, n));
        let mut waiting: Vec<_> = (1..=16).map(|i| l.unknown(ip(i))).collect();
        use oneshot::error::TryRecvError::{Closed, Empty};
        assert!(waiting.iter_mut().all(|w| w.try_recv() == Err(Empty)));
        let _next = l.unknown(ip(17));
        assert_eq!(waiting[0].try_recv(), Err(Closed));
        let _second = l.unknown(ip(16));
        let _third = l.unknown(ip(16));
        assert_eq!(waiting[15].try_recv(), Err(Closed));
        assert_eq!(waiting[2].try_recv(), Err(Empty));
        let _paired = l.paired.admit(ip(16)).unwrap();
    }
}
