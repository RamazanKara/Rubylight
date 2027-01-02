//! Input gets its own wake and one send turn. The queue lock covers only the
//! semantic drain. QUIC writes and decoder work never run on this thread.
use super::*;
use crate::input::Sender;
use rubylight_native::wire::{
    datagram::{FIRST_DATAGRAM, HEADER_BYTES, TAG_BYTES, newer},
    input::Confirmed,
    stream,
};
use std::sync::atomic::AtomicBool;
use std::{thread, time::Instant};

#[derive(Default)]
pub(super) struct Signal {
    wake: OnceLock<thread::Thread>,
    next: Mutex<Notice>,
    pub generations: [AtomicU16; 16],
}

#[derive(Default)]
struct Notice {
    ack: Option<(u16, u32)>,
    lost: Option<u16>,
}

impl Signal {
    pub fn wake(&self) {
        if let Some(thread) = self.wake.get() {
            thread.unpark();
        }
    }

    #[cfg(test)]
    pub(in crate::play) fn register_wake_for_test(&self, thread: thread::Thread) {
        let _ = self.wake.set(thread);
    }
    pub fn ack(&self, round: u16, number: u32) {
        if round == 0 {
            return;
        }
        let mut next = self.next.lock().unwrap();
        if next
            .ack
            .is_none_or(|(old, n)| newer(round, old) || round == old && number > n)
        {
            next.ack = Some((round, number));
        }
        drop(next);
        self.wake();
    }
    pub fn lost(&self, lease: u16) {
        self.next.lock().unwrap().lost = Some(lease);
        self.wake();
    }
}

pub struct Driver {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Driver {
    pub fn waker(&self) -> thread::Thread {
        self.worker.as_ref().unwrap().thread().clone()
    }
    pub fn signal_stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    pub fn join_until(&mut self, deadline: Instant) {
        self.signal_stop();
        if let Some(worker) = self.worker.take() {
            let _ = nightjar_engine::session::shared::join_bounded(
                worker,
                "native input",
                deadline,
                &|line| eprintln!("nightjar: {line}"),
            );
        }
    }
}
impl Drop for Driver {
    fn drop(&mut self) {
        self.join_until(Instant::now() + nightjar_engine::session::shared::TEARDOWN_JOIN_BUDGET);
    }
}

impl Play {
    pub fn start_input(
        &self,
        mut drain: impl FnMut(Instant, &mut Sender) -> Option<Instant> + Send + 'static,
    ) -> io::Result<Option<Driver>> {
        let active = self.live.current();
        if active.sockets.inputs.is_none() {
            return Ok(None);
        }
        let Some(p) = active.answer.tracks.pictures.first().copied() else {
            return Ok(None);
        };
        let live = self.live.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new().name("Input".into()).spawn(move || {
            let _ = live.input.wake.set(thread::current());
            let mut id = active.answer.attachment.id;
            drop(active);
            let mut sender = Sender::new(p.surface, p.transform);
            let mut buf = Vec::with_capacity(FIRST_DATAGRAM);
            let mut retry = None;
            let origin = Instant::now();
            while !stopping.load(Ordering::Acquire) && live.termination.get().is_none() {
                let active = live.current();
                let sockets = &active.sockets;
                let Some(inputs) = &sockets.inputs else { break };
                // No input can leave on a silent path. Keep absorbing local
                // transitions into Sender's held state so releases and queued
                // events during silence/outage/backgrounding are never replayed.
                if inputs.closed.load(Ordering::Acquire)
                    || sockets.route.silent.load(Ordering::Acquire)
                {
                    sender.begin_offline();
                    if let Some(lease) = live.input.next.lock().unwrap().lost.take() {
                        sender.lost(lease);
                    }
                    let _ = drain(Instant::now(), &mut sender);
                    thread::park();
                    continue;
                }
                inputs.driver.get_or_init(thread::current);
                let now = Instant::now();
                let returned_from_offline = if sender.offline() {
                    let _ = drain(now, &mut sender);
                    sender.end_offline()
                } else {
                    None
                };
                let ms = now.duration_since(origin).as_millis() as u64;
                let next = std::mem::take(&mut *live.input.next.lock().unwrap());
                if let Some(lease) = next.lost {
                    sender.lost(lease);
                }
                let mut new_round = false;
                if id != active.answer.attachment.id {
                    id = active.answer.attachment.id;
                    if returned_from_offline.is_none() {
                        sender.begin_offline();
                        let _ = drain(now, &mut sender);
                        let _ = sender.end_offline();
                    }
                    sender.forget_offline_departures();
                    sender.text.clear();
                    sender.state.clear();
                    sender.log.restart(&mut sender.text);
                    new_round = true;
                } else {
                    let will_new_round = next
                        .ack
                        .is_some_and(|(round, _)| round != 0 && newer(round, sender.log.round()))
                        || sender.log.deadline_ms().is_some_and(|due| ms >= due);
                    if will_new_round {
                        if returned_from_offline.is_none() {
                            sender.begin_offline();
                            let _ = drain(now, &mut sender);
                            let _ = sender.end_offline();
                        }
                        sender.forget_offline_departures();
                    }
                    let mut attrs = Vec::new();
                    let progress = match next.ack {
                        Some((round, n)) => sender.log.confirmed(ms, round, n, &mut attrs),
                        None => sender.log.timeout(ms, &mut attrs),
                    };
                    match progress {
                        Confirmed::NewRound => {
                            if returned_from_offline.is_none() && !will_new_round {
                                sender.begin_offline();
                                let _ = drain(now, &mut sender);
                                let _ = sender.end_offline();
                            }
                            sender.text = attrs;
                            sender.state.clear();
                            new_round = true;
                        }
                        Confirmed::Close(code) => {
                            active.connection.close(code);
                            break;
                        }
                        Confirmed::Here => {
                            sender.text.extend_from_slice(&attrs);
                        }
                    }
                }
                if new_round {
                    sender.restore();
                } else if let Some(before) = returned_from_offline {
                    sender.reconcile(before);
                }
                sender.replay();
                let due = drain(now, &mut sender);
                let mut detached = false;
                for (id, generation) in live.input.generations.iter().enumerate() {
                    let new = sender.log.generation(id as u8).unwrap_or_default();
                    let old = generation.load(Ordering::Relaxed);
                    if old != new {
                        generation.store(new, Ordering::Release);
                        detached |= old != 0;
                    }
                }
                if detached {
                    sockets.wake_sound();
                }
                if sender.log.fresh() || retry.is_some_and(|at| now >= at) {
                    buf.clear();
                    buf.resize(HEADER_BYTES, 0);
                    if sender.log.write(ms, &mut buf) {
                        buf.resize(buf.len() + TAG_BYTES, 0);
                        let _ = sockets.send(&mut buf);
                    }
                    retry = sender
                        .log
                        .repeat_after_ms()
                        .map(|delay| now + Duration::from_millis(delay.into()));
                } else if sender.log.repeat_after_ms().is_none() {
                    retry = None
                }
                if !inputs.queue(&mut sender.text, &mut sender.state) {
                    active.connection.close(close::INPUT_STALLED);
                    break;
                }
                let deadline = sender
                    .log
                    .deadline_ms()
                    .map(|at| origin + Duration::from_millis(at));
                match [due, retry, deadline].into_iter().flatten().min() {
                    Some(at) => thread::park_timeout(at.saturating_duration_since(Instant::now())),
                    None => thread::park(),
                }
            }
        })?;
        Ok(Some(Driver {
            stop,
            worker: Some(worker),
        }))
    }
}

type Batch = (Instant, Vec<u8>);
pub(super) struct Records {
    driver: Arc<OnceLock<thread::Thread>>,
    pub closed: AtomicBool,
    text: tokio::sync::mpsc::Sender<Batch>,
    pub state: tokio::sync::mpsc::Sender<Batch>,
    pub offers: rubylight_native::fetch::Offers,
}
impl Records {
    pub fn new(connection: &Connection) -> Self {
        let driver = Arc::new(OnceLock::new());
        Self {
            offers: Default::default(),
            closed: AtomicBool::new(false),
            text: writer(connection, stream::TEXT, driver.clone()),
            state: writer(connection, stream::STATE, driver.clone()),
            driver,
        }
    }
    fn queue(&self, text: &mut Vec<u8>, state: &mut Vec<u8>) -> bool {
        for (tx, buf) in [(&self.text, text), (&self.state, state)] {
            if buf.is_empty() {
                continue;
            }
            match tx.try_reserve() {
                Ok(slot) => slot.send((Instant::now(), std::mem::take(buf))),
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                Err(_) => return false,
            }
        }
        true
    }
}

// Separate streams, each with at most eight batches (text <= 10 KiB,
// battery <= 2 KiB per batch) plus the one being written, for at most 1 s.
fn writer(
    connection: &Connection,
    kind: u16,
    driver: Arc<OnceLock<thread::Thread>>,
) -> tokio::sync::mpsc::Sender<Batch> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Batch>(8);
    let conn = connection.clone();
    tokio::spawn(async move {
        let mut stream = None;
        while let Some((at, bytes)) = rx.recv().await {
            // A long paste by itself has no UDP confirmation to wake the
            // input thread. A free slot lets it drain the next UTF-8 prefix.
            if let Some(thread) = driver.get() {
                thread.unpark();
            }
            let send = async {
                if stream.is_none() {
                    stream = Some(conn.open(kind).await?);
                }
                let mut rest = &bytes[..];
                while !rest.is_empty() {
                    let max = if kind == stream::STATE {
                        record::MAX_STATE
                    } else {
                        record::MAX_TEXT
                    };
                    let (_, n) = record::next(rest, max)
                        .ok()
                        .flatten()
                        .ok_or(io::ErrorKind::InvalidData)?;
                    stream.as_mut().unwrap().write_record(&rest[..n]).await?;
                    rest = &rest[n..];
                }
                Ok::<_, io::Error>(())
            };
            if !matches!(
                timeout(Duration::from_secs(1).saturating_sub(at.elapsed()), send).await,
                Ok(Ok(()))
            ) {
                conn.close(close::INPUT_STALLED);
                break;
            }
        }
    });
    tx
}
