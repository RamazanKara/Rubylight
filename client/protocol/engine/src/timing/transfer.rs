//! A cursor belongs to the exact report that armed this tap. Reconnecting
//! can finish a transfer but never attaches a new game to an old handle.
use super::{capture::Collector, *};
use rubylight_native_api::timing_report::Chunk;

#[derive(Default)]
pub(super) struct Transfer {
    id: u64,
    collector: Option<Collector>,
    chunks: Option<Vec<Chunk>>,
    retries: u8,
}
impl Transfer {
    pub fn observe(
        &mut self,
        s: &Status,
        tap: &Arc<Tap>,
        on_reset: Option<&Arc<dyn Fn() + Send + Sync>>,
    ) {
        if s.handle != self.id
            || !matches!(s.phase, Phase::Recording | Phase::Draining | Phase::Waiting)
        {
            *self = Self::default();
        }
        if s.phase == Phase::Recording && s.consent == Some(true) && self.id == 0 {
            self.id = s.handle;
            self.collector = Collector::start(tap.clone(), s.elapsed_ms, on_reset.cloned());
        }
        if s.phase != Phase::Waiting || self.id != s.handle || self.chunks.is_some() {
            return;
        }
        let mut rows = self
            .collector
            .take()
            .and_then(Collector::stop)
            .map(|w| {
                w.finish(
                    &s.origins,
                    s.first.zip(s.last),
                    crate::session::now_us() as i64,
                )
            })
            .unwrap_or_else(|| capture::Data {
                lost: 1,
                ..Default::default()
            });
        if s.first.is_none() || s.last.is_none() {
            rows.pictures.clear();
        }
        if s.origins.is_empty() {
            rows.seconds.clear();
            rows.clocks.clear();
        }
        self.chunks = request(s, Action::Status).chunks(
            &rows.pictures,
            &rows.seconds,
            &rows.clocks,
            rows.lost,
        );
    }
    pub fn pending(&self, s: &Status) -> Option<Chunk> {
        if self.retries >= 3 || self.id != s.handle || s.phase != Phase::Waiting {
            return None;
        }
        self.chunks.as_ref()?.get(s.next as usize).cloned()
    }
    pub fn acknowledged(&mut self, ok: bool) {
        self.retries = if ok {
            0
        } else {
            self.retries.saturating_add(1)
        };
    }
    pub fn stalled(&self) -> bool {
        self.retries >= 3
    }
    pub fn local_copy(&self, s: &Status) -> Option<Vec<u8>> {
        let mut data = capture::Data::default();
        for c in self.chunks.as_ref()? {
            data.pictures.extend_from_slice(&c.pictures);
            data.seconds.extend_from_slice(&c.seconds);
            data.lost = c.finished.unwrap_or_default();
        }
        data.archive(i64::from(s.elapsed_ms) * 1000, s.stop, 7)
    }
}
