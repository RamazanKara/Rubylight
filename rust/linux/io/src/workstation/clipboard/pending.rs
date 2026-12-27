//! At most one private selection conversion per worker. The media loop polls
//! for its result and never waits on the application that owns the selection.
use anyhow::{Result, ensure};
use butterpollo_session::workstation::supervisor::rpc::FenceScope;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{Builder, JoinHandle};

pub(super) struct Pending<K, T> {
    key: K,
    cancelled: Arc<AtomicBool>,
    task: JoinHandle<Result<T>>,
}

impl<K: Eq, T: Send + 'static> Pending<K, T> {
    pub fn poll(
        slot: &mut Option<Self>,
        key: K,
        read: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        if let Some(job) = slot {
            if job.key != key {
                job.cancel();
            }
            if !job.task.is_finished() {
                return Ok(None);
            }
            let job = slot.take().unwrap();
            if !job.cancelled.load(Ordering::Acquire) {
                return job
                    .task
                    .join()
                    .unwrap_or_else(|_| anyhow::bail!("clipboard reader stopped"))
                    .map(Some);
            }
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let task = Builder::new()
            .name("work-selection".into())
            .spawn(move || {
                let _scope = FenceScope::enter(move || flag.load(Ordering::Acquire));
                ensure!(!super::fenced());
                read()
            })?;
        *slot = Some(Self {
            key,
            cancelled,
            task,
        });
        Ok(None)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl<T> Pending<(u32, Option<super::Kind>), T> {
    pub fn reading(&self, revision: u32, inspected: bool) -> bool {
        self.key.0 == revision
            && self.key.1.is_some()
            && (!inspected || !self.task.is_finished())
            && !self.cancelled.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn slow_owner_does_not_hold_the_pump_or_supply_a_replacement_grant() {
        let (send, receive) = mpsc::channel();
        let mut slot = None;
        assert_eq!(
            Pending::poll(&mut slot, 1, move || Ok(
                receive.recv_timeout(Duration::from_secs(2))?
            ))
            .unwrap(),
            None
        );
        assert_eq!(Pending::poll(&mut slot, 1, || panic!()).unwrap(), None);
        slot.as_ref().unwrap().cancel();
        send.send(10).ok();
        while !slot.as_ref().unwrap().task.is_finished() {
            std::thread::yield_now();
        }
        assert_eq!(Pending::poll(&mut slot, 1, || Ok(20)).unwrap(), None);
        while !slot.as_ref().unwrap().task.is_finished() {
            std::thread::yield_now();
        }
        assert_eq!(Pending::poll(&mut slot, 1, || panic!()).unwrap(), Some(20));
        assert!(slot.is_none());
    }

    #[test]
    fn a_timeout_does_not_consume_the_revision() {
        let mut slot = None;
        Pending::poll(&mut slot, 7, || anyhow::bail!("timeout")).unwrap();
        while !slot.as_ref().unwrap().task.is_finished() {
            std::thread::yield_now();
        }
        assert!(Pending::poll(&mut slot, 7, || panic!()).is_err());
        Pending::poll(&mut slot, 7, || Ok(42)).unwrap();
        while !slot.as_ref().unwrap().task.is_finished() {
            std::thread::yield_now();
        }
        assert_eq!(Pending::poll(&mut slot, 7, || panic!()).unwrap(), Some(42));
    }
}
