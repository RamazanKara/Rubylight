//! Handshakes, unpaired devices and pending approvals spend separate budgets.
use butterpollo_stream::{network::peer_group, tls};
use std::{
    collections::VecDeque,
    net::IpAddr,
    sync::{Arc, Mutex},
};
use tokio::sync::{Semaphore, oneshot};

pub(crate) const HANDSHAKES: usize = 64;
const UNKNOWN: usize = 16;
const PER_GROUP: usize = 2;
const APPROVALS: usize = 4;

pub(crate) struct Limits {
    pub paired: tls::Admission,
    pub handshakes: Arc<Semaphore>,
    pub approvals: Semaphore,
    pub large: Arc<Semaphore>,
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
            large: Arc::new(Semaphore::new(2)),
            waiting: Mutex::default(),
        }
    }
}

impl Limits {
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
