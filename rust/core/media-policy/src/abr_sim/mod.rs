//! Deterministic ABR and pacing regression simulator: Rubylight's own controllers in a closed
//! loop with models of the link, the host's sender and the client's reports.
//!
//! Adapted from Punktfunk's `abr/sim` (<https://github.com/punktfunk/punktfunk>, Copyright (c)
//! 2026 unom - Enrico Bühler, used under the MIT license); modified for Rubylight in 2026. The
//! method is Punktfunk's: integer arithmetic (kbps, bytes, µs) and an inline splitmix64 seeded
//! per scenario, an `Instant` that is `base + Duration`, a table of recorded and modelled links
//! ([`scenarios`]), and a checked-in numeric baseline ([`baseline`]) compared for equality.
//!
//! What runs is a whole stream ([`stream`]): the production controllers for bitrate, repair and
//! send speed, wired as the session wires them, behind the production pacer. Several streams, TCP
//! downloads ([`download`]) and other traffic can share the link ([`link`]).
//!
//! Nothing here changes production behaviour. The controllers are the fixed point: a change that
//! moves a cell re-blesses `baseline.tsv` in the same diff
//! (`ABR_SIM_BLESS=1 python tools/dev.py cargo -- test -p butterpollo-media-policy --lib
//! abr_sim -- --include-ignored`) and the reviewer reads which rows moved and why.
//!
//! The controllers keep a few floating-point terms (`powf`, `exp`), whose last bit may differ
//! on another C library: the baseline is compared on x86_64 Windows, where the host builds;
//! every target still checks that a run is reproducible and the behavioural assertions in
//! [`baseline`].

mod air;
mod baseline;
mod download;
mod link;
#[path = "../native_sim/mod.rs"]
mod native_sim;
mod pace;
mod pie;
mod scenarios;
mod stream;

use std::collections::BTreeMap;
use std::time::Instant;

use download::{Download, Heard};
use link::{Link, LinkCfg};
use stream::{Report, Stream, Trace};

/// The first seconds, while streams still join and their controllers do not know the link yet.
const START_US: u64 = 5_000_000;
/// How much later than one frame time a picture may be before it counts as late.
const LATE_US: u64 = 5_000;
const QUEUE_EVERY_US: u64 = 100_000;
/// Further streams join one after another, not in step with each other's pictures.
const NEXT_STREAM_US: u64 = 1_002_700;
const DOWNLOAD_FROM_US: u64 = 1_500_000;

/// splitmix64: one word of state, no dependency, identical everywhere.
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform over `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }

    fn chance_ppm(&mut self, ppm: u32) -> bool {
        self.below(1_000_000) < u64::from(ppm)
    }
}

/// What the source hands the encoder until `until_ms`.
#[derive(Clone, Copy, Debug)]
struct ContentPhase {
    until_ms: u64,
    /// Share of the per-frame allowance a frame fills.
    fill_pct: u32,
    /// What the picture needs at most, encoder kbps: a calm scene takes this much however high
    /// the bitrate, and fills its frames once the bitrate is below it.
    need_kbps: u32,
    /// Still picture: frames are a few packets.
    idle: bool,
    /// The game draws one picture for this many of the stream's, and the host sends no repeats.
    every: u64,
}

impl Default for ContentPhase {
    fn default() -> Self {
        ContentPhase {
            until_ms: u64::MAX,
            fill_pct: 90,
            need_kbps: u32::MAX,
            idle: false,
            every: 1,
        }
    }
}

/// The stream the host sends: what the client negotiated, and which controllers run.
#[derive(Clone, Debug)]
struct StreamCfg {
    requested_kbps: u32,
    width: u32,
    height: u32,
    fps: u32,
    /// Use the optional GF(2^16) packetizer in a paired comparison.
    gf16: bool,
    /// The client says it is on Wi-Fi (`clientWireless`, which stock Moonlight does not send):
    /// route pacing keeps twice the bitrate.
    wireless: bool,
    /// It comes from the internet, and the host knows no speed for its link.
    away: bool,
    /// The speed of its wired port in Mbps, which Nightjar tells; 0 for unknown.
    port_mbps: u32,
    /// `link_rate_adaptation` (on by default).
    link_rate: bool,
    /// Older clients send the same heartbeat with no video progress.
    progress_pings: bool,
    /// `congestion_control` with 0x5547 arrival feedback.
    congestion: bool,
    content: Vec<ContentPhase>,
    /// Frame sizes vary ± this much.
    size_jitter_pct: u32,
    /// The stream's first keyframe, in percent of an ordinary frame.
    keyframe_pct: u32,
    /// A long-term reference repair answering a reference invalidation, in percent of an
    /// ordinary frame: it predicts from an older picture, so it codes more than one frame of
    /// change. The host answers invalidations with these, not keyframes (`ltr.rs`).
    repair_pct: u32,
    /// How long the client takes to report on a frame, the way back aside.
    feedback_ms: u64,
    /// The client says which blocks lost packets (`FEC_STATUS_FEATURE`) and, to a host that
    /// asks, when each packet arrived. Without, it only asks for repairs.
    reports: bool,
    /// The encoder writes at least this much, whatever it is asked for.
    lowest_kbps: u32,
    /// What the client's socket holds, in KiB; 0 for enough ([`stream::Socket`]).
    recv_buf_kib: u32,
    /// How many such streams share the link, one more every [`NEXT_STREAM_US`].
    count: usize,
}

impl StreamCfg {
    fn phase(&self, now_ms: u64) -> ContentPhase {
        let phase = self.content.iter().find(|p| now_ms < p.until_ms);
        *phase.unwrap_or(&self.content[self.content.len() - 1])
    }
}

impl Default for StreamCfg {
    fn default() -> Self {
        StreamCfg {
            requested_kbps: 50_000,
            width: 1920,
            height: 1080,
            fps: 60,
            gf16: false,
            wireless: false,
            away: false,
            port_mbps: 0,
            link_rate: true,
            progress_pings: true,
            congestion: false,
            content: vec![ContentPhase::default()],
            size_jitter_pct: 20,
            keyframe_pct: 300,
            repair_pct: 150,
            feedback_ms: 2,
            reports: true,
            lowest_kbps: 0,
            recv_buf_kib: 0,
            count: 1,
        }
    }
}

#[derive(Clone)]
struct Scenario {
    name: &'static str,
    seed: u64,
    duration_ms: u64,
    link: LinkCfg,
    stream: StreamCfg,
    /// The encoder rate this link can hold, and the time from which the run is judged on
    /// reaching 90 % of it (`to90_s`): the start, or the last time capacity came back.
    achievable_kbps: u32,
    recover_from_ms: u64,
}

/// What the runs of one scenario did, every figure an integer: the mean of all their streams, or
/// the sum for counts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Metrics {
    mean_kbps: u32,
    /// The stream with the lowest bitrate: whether several share fairly.
    least_kbps: u32,
    delivered_kbps: u32,
    download_kbps: u32,
    to90_s: u64,
    cuts: u32,
    probes: u32,
    failed_probes: u32,
    /// Pictures not shown, as they or one before them never arrived whole or the host skipped
    /// them, per ten minutes.
    lost_10min: u64,
    /// Pictures lost or [`LATE_US`] later than one frame time: in the first [`START_US`], and
    /// after it. The delays and the lost pictures are of those after it.
    start_late_permille: u32,
    late_permille: u32,
    delay_p50_us: u64,
    delay_p99_us: u64,
    /// Repair's share of the packets sent.
    repair_permille: u32,
    queue_p95_ms: u64,
    over_link_pct: u32,
    decisions: u32,
}

const HEADER: &str = "scenario\tmean_kbps\tleast_kbps\tdelivered_kbps\tdownload_kbps\tto90_s\tcuts\tprobes\tfailed_probes\tlost_10min\tstart_late_permille\tlate_permille\tdelay_p50_us\tdelay_p99_us\trepair_permille\tqueue_p95_ms\tover_link_pct\tdecisions_fnv1a";

impl Metrics {
    fn row(&self, name: &str) -> String {
        format!(
            "{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:08x}",
            self.mean_kbps,
            self.least_kbps,
            self.delivered_kbps,
            self.download_kbps,
            self.to90_s,
            self.cuts,
            self.probes,
            self.failed_probes,
            self.lost_10min,
            self.start_late_permille,
            self.late_permille,
            self.delay_p50_us,
            self.delay_p99_us,
            self.repair_permille,
            self.queue_p95_ms,
            self.over_link_pct,
            self.decisions,
        )
    }
}

/// 32-bit FNV-1a over every decision a controller logged: when, which, what and to where.
struct Fnv(u32);

impl Fnv {
    fn new() -> Self {
        Fnv(0x811c_9dc5)
    }

    fn eat(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u32::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0193);
        }
    }

    fn log(&mut self, now_us: u64, what: std::fmt::Arguments) {
        self.eat(&now_us.to_le_bytes());
        self.eat(what.to_string().as_bytes());
    }
}

/// Who an event is for.
#[derive(Clone, Copy, Debug)]
enum Who {
    Stream(usize),
    Download(usize),
}

enum Event {
    /// The host captures the next picture.
    Capture,
    /// The sender may send again.
    Send,
    /// The control loop, the client's ping, ENet's own.
    Tick,
    Ping,
    RoundTrip,
    /// A client report reaches the host; an acknowledgement or a gap reaches a download's sender.
    Report(Report),
    Heard(Heard),
}

/// What is still to happen, in time order; ties in the order they were added.
#[derive(Default)]
struct Agenda {
    due: BTreeMap<(u64, u64), (Who, Event)>,
    added: u64,
}

impl Agenda {
    fn add(&mut self, at_us: u64, who: Who, event: Event) {
        self.added += 1;
        self.due.insert((at_us, self.added), (who, event));
    }
}

/// Everything a run keeps for its metrics.
struct Run {
    streams: Vec<Trace>,
    /// Queue delay every [`QUEUE_EVERY_US`], µs.
    queue: Vec<u64>,
    /// Mean capacity in every second, kbps; for a radio its own speed, whoever else uses it.
    capacity: Vec<u32>,
    download_bytes: u64,
}

fn simulate(sc: &Scenario, seed: u64) -> Run {
    simulate_with_drain(sc, seed, 0)
}

/// In the paired comparison, finish pending pictures on both sides. Count
/// the same interval of download traffic even when a drain was requested.
fn simulate_with_drain(sc: &Scenario, seed: u64, drain_us: u64) -> Run {
    let base = Instant::now();
    let end_us = sc.duration_ms * 1_000;
    let seconds = (end_us + drain_us).div_ceil(1_000_000) as usize;
    let mut link = Link::new(sc.link.clone(), seed);
    let mut agenda = Agenda::default();
    let mut streams: Vec<Stream> = (0..sc.stream.count)
        .map(|i| {
            let who = Who::Stream(i);
            let (seed, start) = (seed ^ ((i as u64) << 32), i as u64 * NEXT_STREAM_US);
            Stream::new(&sc.stream, seed, who, base, start, seconds, &mut agenda)
        })
        .collect();
    let mut downloads: Vec<Download> = (0..sc.link.downloads)
        .map(|i| {
            agenda.add(DOWNLOAD_FROM_US, Who::Download(i), Event::Send);
            Download::new()
        })
        .collect();
    let mut queue = Vec::new();
    let mut now = 0;
    let mut downloaded = None;
    while let Some(((due, _), (who, event))) = agenda.due.pop_first()
        && due < end_us + drain_us
    {
        if due >= end_us {
            downloaded.get_or_insert_with(|| downloads.iter().map(|d| d.delivered_bytes).sum());
            if matches!(event, Event::Capture) {
                continue;
            }
        }
        // A block's fate can be settled before its last packet is sent.
        now = due.max(now);
        while queue.len() as u64 * QUEUE_EVERY_US <= now {
            queue.push(link.queue_us(queue.len() as u64 * QUEUE_EVERY_US));
        }
        match who {
            Who::Stream(i) => streams[i].on(now, event, &mut link, &mut agenda),
            Who::Download(i) => {
                if let Event::Heard(what) = event {
                    downloads[i].heard(now, what);
                }
                downloads[i].send(now, who, &mut link, &mut agenda);
            }
        }
    }
    Run {
        streams: streams.into_iter().map(|stream| stream.trace).collect(),
        queue,
        capacity: (0..seconds as u64)
            .map(|s| {
                (0..5)
                    .map(|i| link.nominal_kbps(s * 1_000 + i * 200) / 5)
                    .sum()
            })
            .collect(),
        download_bytes: downloaded
            .unwrap_or_else(|| downloads.iter().map(|d| d.delivered_bytes).sum()),
    }
}

/// Several runs of one scenario, which differ in their chances alone. With 5, other chances for
/// the sender's timer move `mean_kbps` by 10 % at most (three standard errors) in all scenarios but
/// the [`scenarios::NOISY`]; with 24, these by 8 %.
fn run(sc: &Scenario) -> Metrics {
    let noisy = scenarios::NOISY.contains(&sc.name);
    let runs: Vec<Run> = (0..if noisy { 24 } else { 5 })
        .map(|i| simulate(sc, sc.seed ^ (i << 56)))
        .collect();
    metrics(sc, &runs)
}

/// The value below which `percent` of the sorted `values` lie.
fn percentile(values: &[u64], percent: usize) -> u64 {
    let at = (values.len() * percent / 100).min(values.len().saturating_sub(1));
    values.get(at).copied().unwrap_or(0)
}

fn metrics(sc: &Scenario, runs: &[Run]) -> Metrics {
    let streams: Vec<&Trace> = runs.iter().flat_map(|run| &run.streams).collect();
    let count = streams.len().max(1) as u64;
    let millis = sc.duration_ms.max(1);
    let sum = |of: fn(&Trace) -> u64| streams.iter().map(|t| of(t)).sum::<u64>();
    let means: Vec<u64> = streams
        .iter()
        .map(|t| {
            t.frames.iter().map(|f| u64::from(f.kbps)).sum::<u64>() / t.frames.len().max(1) as u64
        })
        .collect();
    let target = u64::from(sc.achievable_kbps) * 9 / 10;
    // The run that took longest: one that never gets there must show.
    let to90_s = runs
        .iter()
        .map(|run| {
            run.streams[0]
                .frames
                .iter()
                .map(|f| (f.at_us / 1_000, u64::from(f.kbps)))
                .find(|(ms, kbps)| *ms >= sc.recover_from_ms && *kbps >= target)
                .map_or(99_999, |(ms, _)| (ms - sc.recover_from_ms) / 1_000)
        })
        .max()
        .unwrap_or(0);
    let mut queue: Vec<u64> = runs.iter().flat_map(|run| run.queue.clone()).collect();
    queue.sort_unstable();
    let seconds: usize = runs.iter().map(|run| run.capacity.len()).sum();
    let over: usize = runs
        .iter()
        .map(|run| {
            let offered = |s: usize| run.streams.iter().map(|t| t.offered[s]).sum::<u64>();
            let over = |&(s, kbps): &(usize, &u32)| offered(s) * 8 > u64::from(*kbps) * 1_000;
            run.capacity.iter().enumerate().filter(over).count()
        })
        .sum();
    // What the person watching gets: the start of a stream apart from the rest of it.
    let on_time = 1_000_000 / u64::from(sc.stream.fps.max(1)) + LATE_US;
    let (mut start, mut rest) = ((0u64, 0u64), (0u64, 0u64));
    let (mut delays, mut lost) = (Vec::new(), 0);
    for t in &streams {
        // The last pictures may still be on their way.
        for f in t
            .frames
            .iter()
            .filter(|f| f.at_us + 1_000_000 < millis * 1_000)
        {
            let part = if f.at_us < START_US {
                &mut start
            } else {
                &mut rest
            };
            part.0 += u64::from(
                f.delay_us
                    .is_none_or(|us| us > on_time + sc.link.base_delay_us(f.at_us)),
            );
            part.1 += 1;
            if f.at_us >= START_US {
                lost += u64::from(f.delay_us.is_none());
                delays.extend(f.delay_us);
            }
        }
    }
    delays.sort_unstable();
    let mut decisions = Fnv::new();
    // A run without a single decision leaves the empty hash.
    for t in streams.iter().filter(|t| t.decisions.0 != Fnv::new().0) {
        decisions.eat(&t.decisions.0.to_le_bytes());
    }
    Metrics {
        mean_kbps: (means.iter().sum::<u64>() / count) as u32,
        least_kbps: means.iter().min().copied().unwrap_or(0) as u32,
        delivered_kbps: (sum(|t| t.delivered_bytes) * 8 / millis / count) as u32,
        download_kbps: (runs.iter().map(|run| run.download_bytes).sum::<u64>() * 8
            / millis
            / runs.len() as u64) as u32,
        to90_s,
        cuts: sum(|t| u64::from(t.cuts)) as u32,
        probes: sum(|t| u64::from(t.probes)) as u32,
        failed_probes: sum(|t| u64::from(t.failed_probes)) as u32,
        lost_10min: lost * 600 * u64::from(sc.stream.fps) / rest.1.max(1),
        start_late_permille: (start.0 * 1_000 / start.1.max(1)) as u32,
        late_permille: (rest.0 * 1_000 / rest.1.max(1)) as u32,
        delay_p50_us: percentile(&delays, 50),
        delay_p99_us: percentile(&delays, 99),
        repair_permille: (sum(|t| t.packets.1) * 1_000 / sum(|t| t.packets.0).max(1)) as u32,
        queue_p95_ms: percentile(&queue, 95) / 1_000,
        over_link_pct: (over * 100 / seconds.max(1)) as u32,
        decisions: decisions.0,
    }
}
