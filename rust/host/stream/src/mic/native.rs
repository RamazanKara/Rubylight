//! Native Play feeds the existing microphone worker. A stale attachment
//! never enters the decoder, even if its packets were already queued.
use super::{Counters, Receiver, Session};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, Weak, atomic::Ordering},
    time::{Duration, Instant},
};

pub trait Microphone: Send + Sync {
    fn speaking(&self, track: u16, epoch: u16) -> Option<Arc<Session>>;
}
struct Packet {
    source: Weak<dyn Microphone>,
    track: u16,
    epoch: u16,
    at: Instant,
    position: u32,
    samples: u32,
    size: usize,
    data: [u8; rubylight_wire::mic::MAX_PACKET_BYTES],
}
const LIMIT: usize = 8;
pub(super) struct Queue(Mutex<VecDeque<Packet>>);
impl Default for Queue {
    fn default() -> Self {
        Self(Mutex::new(VecDeque::with_capacity(LIMIT)))
    }
}
impl Counters {
    pub(crate) fn enqueue(
        &self,
        source: Weak<dyn Microphone>,
        track: u16,
        epoch: u16,
        position: u32,
        samples: u32,
        opus: &[u8],
    ) -> bool {
        if opus.len() > rubylight_wire::mic::MAX_PACKET_BYTES || !matches!(samples, 480 | 960) {
            return false;
        }
        let mut q = self.queue.0.lock().unwrap();
        if q.len() == LIMIT {
            q.pop_front();
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        let mut packet = Packet {
            source,
            track,
            epoch,
            position,
            samples,
            at: Instant::now(),
            size: opus.len(),
            data: [0; rubylight_wire::mic::MAX_PACKET_BYTES],
        };
        packet.data[..opus.len()].copy_from_slice(opus);
        q.push_back(packet);
        q.len() == 1
    }
}
#[derive(Default)]
pub(super) struct Clock {
    session: Weak<Session>,
    epoch: u16,
    position: u32,
    samples: u32,
    sequence: u16,
}
impl Clock {
    fn advance(&mut self, session: &Arc<Session>, p: &Packet) -> Option<u16> {
        if self.session.ptr_eq(&Arc::downgrade(session)) && self.epoch == p.epoch {
            let delta = p.position.wrapping_sub(self.position);
            if delta < self.samples || delta >= 1 << 31 || !delta.is_multiple_of(480) {
                return None;
            }
            // Position marks the start of the packet, so the distance to
            // this one includes the length of the *previous* packet.
            let gap = delta - self.samples;
            let steps = 1 + gap.div_ceil(self.samples);
            self.sequence = self.sequence.wrapping_add(steps.min(0x7fff) as u16);
        } else {
            self.session = Arc::downgrade(session);
            self.epoch = p.epoch;
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.position = p.position;
        self.samples = p.samples;
        Some(self.sequence)
    }
}
impl Receiver {
    pub(super) fn receive_native(&mut self) {
        for _ in 0..LIMIT {
            let Some(p) = self.counters.queue.0.lock().unwrap().pop_front() else {
                break;
            };
            if p.at.elapsed() <= Duration::from_millis(60)
                && let Some(source) = p.source.upgrade()
                && let Some(s) = source.speaking(p.track, p.epoch)
                && let Some(seq) = self.origin.advance(&s, &p)
            {
                self.opus.clear();
                self.opus.extend_from_slice(&p.data[..p.size]);
                self.voice(s, seq);
            } else {
                self.counters.refused.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Counters {
    pub fn recorded_mic(self: &Arc<Self>, h: &crate::state::Shared) -> impl FnMut() {
        assert!(h.reconnect_fixture().is_some());
        let mut receiver = Receiver::new(h.clone(), self.clone(), Default::default());
        move || receiver.receive_native()
    }
}
