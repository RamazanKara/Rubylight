//! Desktop and program audio from PipeWire, and Opus.
use crate::pw::{self, Kind, Open, Samples};
use anyhow::{Context, Result};
use butterpollo_media_policy::audio::Limiter;
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

mod opus;
mod samples;
pub use opus::{Opus, OpusDecoder};
use samples::CaptureSamples;

/// What capture asks the graph for: 5.3 ms, where Windows delivers every 10 ms. The whole desktop
/// runs at the pace of its quickest program and PipeWire rounds down to a power of two, so half
/// of this makes games crackle and drops sound on a busy PC. The host's own sinks set a pace
/// of their own (`pw::SINK_QUANTUM`), which wins over this; a real device keeps this one.
const LATENCY_FRAMES: u32 = 256;
/// The most the host lets wait; a reader later than this lost what came before.
const ROOM: Duration = Duration::from_millis(200);

/// Samples between PipeWire's data thread and the reader.
struct Inbox {
    waiting: Mutex<Waiting>,
    ready: Condvar,
}
struct Waiting {
    samples: Vec<f32>,
    limit: usize,
    lost: u64,
    ended: bool,
    trace: Option<Vec<butterpollo_media_policy::audio_cadence::Captured>>,
    position: u64,
}
impl Samples for Inbox {
    fn process(&self, samples: &mut [f32], channels: usize, _: u64) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let frames = (samples.len() / channels) as u64;
        let position = waiting.position;
        waiting.position += frames;
        if let Some(trace) = &mut waiting.trace {
            let now = crate::os_helpers::qpc_ms();
            trace.push(butterpollo_media_policy::audio_cadence::Captured {
                read_ms: now,
                device_qpc_ms: now,
                position,
                frames: frames as u32,
                flags: 0,
            });
        }
        if waiting.samples.len() + samples.len() > waiting.limit {
            waiting.lost += frames;
        } else {
            waiting.samples.extend_from_slice(samples);
        }
        drop(waiting);
        self.ready.notify_one();
    }
    fn ended(&self) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ended = true;
        self.ready.notify_one();
    }
}

/// One PipeWire playback node or sink, converted to the negotiated output format.
struct Input {
    // The discovery worker owns followed streams, including their teardown.
    stream: Option<pw::Stream>,
    inbox: Arc<Inbox>,
    /// The other half of the exchange with the data thread, so neither side allocates.
    taken: Vec<f32>,
    samples: CaptureSamples,
    delivered: Option<u64>,
    source: (usize, u32),
}

/// The first active node drives packet timing. Additional game nodes mix at
/// the same rate without holding up that clock when one of them goes idle.
pub struct Loopback {
    input: Input,
    others: Vec<Input>,
    mix: Vec<f32>,
    /// For the sum of several streams. It runs for one alone too, so the gain a sum needed ends
    /// gradually, and never waits for the next sum.
    limiter: Limiter,
    drained: Option<Instant>,
    process: Option<Arc<process::Selection>>,
}
impl Loopback {
    pub fn new(output_channels: usize) -> Result<Self> {
        Self::new_sink(output_channels, "")
    }
    pub fn new_sink(output_channels: usize, sink: &str) -> Result<Self> {
        Self::new_sink_traced(output_channels, sink, false)
    }
    /// [`Self::new_sink`], recording every captured packet for `drain_trace` when `trace` is set.
    pub fn new_sink_traced(output_channels: usize, sink: &str, trace: bool) -> Result<Self> {
        Self::new_sink_rate_traced(output_channels, 48_000, sink, trace)
    }
    /// [`Self::new_sink_traced`] at `output_rate` Hz (48 kHz for Opus and standard PCM, or
    /// 96/176.4 kHz for negotiated Hi-Res PCM passthrough).
    pub fn new_sink_rate_traced(
        output_channels: usize,
        output_rate: u32,
        sink: &str,
        trace: bool,
    ) -> Result<Self> {
        let connection = pw::connect()?;
        let name = if sink.is_empty() {
            connection
                .default(pw::Default::Sink)
                .context("no audio output is available")?
        } else {
            sink.to_owned()
        };
        let node = connection
            .nodes()
            .into_iter()
            .find(|node| node.is_sink() && node.name == name)
            .with_context(|| format!("the audio output {name} is not available"))?;
        // Following the default sink is the route's business, which reopens the capture.
        Self::open(
            &connection,
            Kind::SinkCapture,
            &name,
            &node.positions(),
            output_channels,
            output_rate,
            trace,
        )
    }
    pub(crate) fn open(
        connection: &Arc<pw::Connection>,
        kind: Kind,
        target: &str,
        positions: &[u32],
        output_channels: usize,
        output_rate: u32,
        trace: bool,
    ) -> Result<Self> {
        let mut input = Input::new(positions, output_channels, output_rate, trace, None)?;
        input.stream = Some(input.listen(connection, kind, target, positions, None)?);
        Ok(Self {
            input,
            others: Vec::new(),
            mix: Vec::new(),
            limiter: Limiter::new(output_rate),
            drained: None,
            process: None,
        })
    }
    pub fn process_identity(&self) -> Option<butterpollo_session::audio_scope::Identity> {
        self.process.as_ref().map(|p| p.root.identity)
    }
    /// Also used before accepting a handoff from the process discovery worker.
    pub fn current(&self) -> bool {
        self.process.as_ref().is_none_or(|p| p.current())
    }
    /// Adding or losing a secondary game stream needn't reset the packet clock.
    /// Retiring the old reader would drain the inbox the new one still needs.
    pub fn continue_from(&mut self, old: &mut Self) -> bool {
        if !Arc::ptr_eq(&self.input.inbox, &old.input.inbox)
            || self.input.samples.output_rate != old.input.samples.output_rate
            || self.input.samples.mix.outputs() != old.input.samples.mix.outputs()
        {
            return false;
        }
        std::mem::swap(&mut self.input, &mut old.input);
        self.drained = old.drained;
        self.limiter = old.limiter;
        true
    }
    /// Wait up to `timeout` for captured audio.
    pub fn wait(&self, timeout: Duration) {
        let waiting = self
            .input
            .inbox
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .input
            .inbox
            .ready
            .wait_timeout_while(waiting, timeout, |w| w.samples.is_empty() && !w.ended);
    }
    pub fn event_driven(&self) -> bool {
        true
    }
    /// The sink's own channel count and speaker mask, before they are
    /// mixed to the output channels; a mask of 0 means the standard order.
    pub fn source(&self) -> (usize, u32) {
        self.input.source
    }
    /// How much audio is held between reads.
    pub fn buffer(&self) -> Duration {
        ROOM
    }
    /// The time since the previous call, None on the first.
    pub fn since_drained(&mut self) -> Option<Duration> {
        let now = Instant::now();
        self.drained
            .replace(now)
            .map(|at| now.saturating_duration_since(at))
    }
    /// None when no audio arrived since the last call, else how much was lost before it
    /// because there was no room.
    pub fn take_delivered(&mut self) -> Option<Duration> {
        self.input
            .delivered
            .take()
            .map(|frames| Duration::from_secs_f64(frames as f64 / 48_000.))
    }
    /// How much captured audio this host discarded since the last call (a backlog trimmed
    /// after a late wake, or the 100 ms cap), in 48 kHz samples.
    pub fn take_trimmed(&mut self) -> u64 {
        self.input.samples.take_trimmed(48_000)
    }
    /// Frames still in the resampler at 48 kHz.
    pub fn queued_frames_48k(&self) -> u64 {
        self.input.samples.queued(48_000)
    }
    /// What this capture holds that will never be sent because it is being dropped.
    pub fn take_discarded(&mut self) -> u64 {
        self.input.samples.take_trimmed(48_000) + self.queued_frames_48k()
    }
    /// Moves what waits into the resampler queue, so a capture being retired counts it.
    pub fn drain_pending(&mut self) {
        self.input.pull_pending();
    }
    /// Moves the packets traced since the last call into `into`; nothing without
    /// `audio_cadence_trace`.
    pub fn drain_trace(&mut self, into: &mut butterpollo_media_policy::audio_cadence::Trace) {
        let mut waiting = self
            .input
            .inbox
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for entry in waiting.trace.iter_mut().flat_map(|trace| trace.drain(..)) {
            into.capture(entry);
        }
    }
    pub fn read(&mut self, frames: usize) -> Result<Option<Vec<f32>>> {
        let mut out = Vec::new();
        Ok(self.read_into(frames, &mut out)?.then_some(out))
    }
    /// As [`Self::read`], into `out` (emptied first), whose room the audio thread reuses for
    /// every packet: whether a whole packet was there.
    pub fn read_into(&mut self, frames: usize, out: &mut Vec<f32>) -> Result<bool> {
        anyhow::ensure!(
            self.current(),
            "the selected audio process or display changed"
        );
        if !self.input.read_into(frames, out, false)? {
            return Ok(false);
        }
        for other in &mut self.others {
            if other.read_into(frames, &mut self.mix, true)? {
                for (sample, extra) in out.iter_mut().zip(&self.mix) {
                    *sample += extra;
                }
            }
        }
        self.limiter.process(out, self.input.samples.mix.outputs());
        Ok(true)
    }
}

impl Input {
    fn new(
        positions: &[u32],
        output_channels: usize,
        output_rate: u32,
        trace: bool,
        inbox: Option<Arc<Inbox>>,
    ) -> Result<Self> {
        use butterpollo_media_policy::audio::{Resampler, SpeakerMix, mix_matrix};
        anyhow::ensure!(!positions.is_empty(), "invalid PipeWire channel count");
        let channels = positions.len();
        let mask = pw::mask(positions);
        let matrix = mix_matrix(channels, mask, output_channels)?;
        let mut resampler = Resampler::with_output_rate(48_000, output_rate, output_channels)?;
        resampler.preallocate_drift_table();
        let limit = (ROOM.as_millis() as usize * 48) * channels;
        let inbox = inbox.unwrap_or_else(|| {
            Arc::new(Inbox {
                waiting: Mutex::new(Waiting {
                    samples: Vec::with_capacity(limit),
                    limit,
                    lost: 0,
                    ended: false,
                    trace: trace.then(Vec::new),
                    position: 0,
                }),
                ready: Condvar::new(),
            })
        });
        Ok(Self {
            stream: None,
            inbox,
            taken: Vec::with_capacity(limit),
            samples: CaptureSamples {
                resampler,
                output_rate: output_rate.max(1),
                arriving: Limiter::new(48_000),
                mix: SpeakerMix::new(matrix, 48_000),
                input: Vec::with_capacity(limit),
                output: Vec::with_capacity(limit / channels * output_channels),
                trimmed: 0,
            },
            delivered: None,
            source: (channels, mask),
        })
    }

    fn listen(
        &self,
        connection: &Arc<pw::Connection>,
        kind: Kind,
        target: &str,
        positions: &[u32],
        deadline: Option<Instant>,
    ) -> Result<pw::Stream> {
        let open = Open {
            kind,
            target: Some(target),
            name: "Rubylight capture",
            rate: 48_000,
            positions,
            latency_frames: LATENCY_FRAMES,
        };
        match deadline {
            None => connection.stream(open, self.inbox.clone()),
            Some(end) => {
                let left = end.saturating_duration_since(Instant::now());
                anyhow::ensure!(!left.is_zero(), "timed out opening application audio");
                connection.stream_with_timeout(open, self.inbox.clone(), left)
            }
        }
    }

    /// `paced` for a node read at another one's pace, as [`CaptureSamples::read_into`] explains.
    fn read_into(&mut self, frames: usize, out: &mut Vec<f32>, paced: bool) -> Result<bool> {
        if let Some(stream) = &self.stream {
            stream.check()?;
        }
        anyhow::ensure!(
            self.pull_pending(),
            "the application's playback stream ended"
        );
        Ok(self.samples.read_into(frames, out, paced))
    }
    fn pull_pending(&mut self) -> bool {
        let (lost, ended) = {
            let mut waiting = self
                .inbox
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if waiting.samples.is_empty() {
                return !waiting.ended;
            }
            std::mem::swap(&mut waiting.samples, &mut self.taken);
            (std::mem::take(&mut waiting.lost), waiting.ended)
        };
        *self.delivered.get_or_insert(0) += lost;
        self.samples.push_packet(&self.taken);
        self.taken.clear();
        !ended
    }
}

mod process;
pub use process::{ProcessActivation, ProcessFollower};

#[cfg(test)]
mod tests;
