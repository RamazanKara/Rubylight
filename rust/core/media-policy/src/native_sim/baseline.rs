//! Twenty-second gates. Durations are microseconds. Compare the same handoffs
//! in each pair and keep losses separate. See README.md for the table.

use super::{Case, LATE_US, Run, Trace, direct::reference};
use std::fmt::Write;

const HEADER: &str = "case\tseed\tfiles\tinput99\tinput+99\tsound99\tsound+99\tmic99\tmic+99\tinputLost\tsoundLost\tmicLost\tpic+50\tpic+99\tstopMax\tanswerMax\tanswers\tacks\tunsent\trouter\tsocket\tbaseSocket\tinitialSocket\tbaseInitialSocket\tdownPm\tupPm\tgapMax\tusb\tretry\tkbps\tendKbps\trecoverUs\thitches\tbaseHitches\thidden\tbaseHidden\tbaseKbps\trefKbps\trefHitches\trefHidden\tgf16Kbps\tgf16Hitches\tgf16Hidden\ttcpKbps\tbaseTcpKbps\trefTcpKbps\tdownKbps\tupKbps\ttcpDownKbps\ttcpUpKbps\ttcpForeignKbps\ttcpVideoKbps\ttcpHitches\ttcpHidden\ttcpInput+99\ttcpSound+99\ttcpMic+99\ttcpInputLost\ttcpSoundLost\ttcpMicLost\tdeltaInputSend\tdeltaInputArrival\tdeltaSoundSend\tdeltaSoundArrival\tdeltaMicSend\tdeltaMicArrival\tbaseLate\tbaseUneven\tbaseP99\tbasePast50\tbaseFreezes\tbaseMedian\trefLate\trefUneven\trefP99\trefPast50\trefFreezes\trefMedian\tfileLate\tfileUneven\tfileP99\tfilePast50\tfileFreezes\tfileMedian\ttcpLate\ttcpUneven\ttcpP99\ttcpPast50\ttcpFreezes\ttcpMedian";

pub(super) fn percentile(mut values: Vec<u64>, p: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    let at = (values.len() * p).div_ceil(100) - 1;
    *values.select_nth_unstable(at).1
}

fn extra(base: &[Option<u64>], loaded: &[Option<u64>]) -> Vec<u64> {
    assert_eq!(base.len(), loaded.len());
    base.iter()
        .zip(loaded)
        .filter_map(|(&a, &b)| Some(b?.saturating_sub(a?)))
        .collect()
}

type Timed = (u64, Option<u64>);

fn direct(base: &[Timed], loaded: &[Timed]) -> (u64, u64, u64) {
    let delays = |s: &[Timed]| s.iter().map(|x| x.1).collect::<Vec<_>>();
    (
        percentile(loaded.iter().map(|x| x.0).collect(), 99),
        percentile(extra(&delays(base), &delays(loaded)), 99),
        loaded.iter().filter(|x| x.1.is_none()).count() as u64,
    )
}

impl Trace {
    fn rate(&self) -> u64 {
        self.tracks.iter().map(|q| q.mean()).sum()
    }
    fn hidden(&self) -> u64 {
        self.tracks.iter().map(|q| q.hidden).sum()
    }
    fn hitches(&self) -> u64 {
        self.tracks.iter().map(|q| q.hitches()).sum()
    }
    /// Use the same threshold for both senders. A sender with a slow
    /// median otherwise earns a bigger allowance for every picture.
    fn scores(&self, reference: &Trace, way_us: u64) -> [u64; 6] {
        assert_eq!(self.tracks.len(), reference.tracks.len());
        let mut late = self.hidden();
        let mut uneven = late;
        let mut freezes = 0;
        let mut delays = Vec::new();
        for (q, other) in self.tracks.iter().zip(&reference.tracks) {
            let bar = percentile(other.shown.clone(), 50) + LATE_US;
            late += q.shown.iter().filter(|&&d| d > bar).count() as u64;
            // The difference between the arrival and capture intervals
            // equals the change in delay, also across missing pictures.
            uneven += q
                .shown
                .windows(2)
                .filter(|w| w[0].abs_diff(w[1]) > LATE_US)
                .count() as u64;
            let mut shown = q.completed.clone();
            shown.sort_unstable();
            freezes += shown.windows(2).filter(|w| w[1] - w[0] > 50_000).count() as u64;
            delays.extend_from_slice(&q.shown);
        }
        let past = delays.iter().filter(|&&d| d > way_us + 50_000).count() as u64;
        [
            late,
            uneven,
            percentile(delays.clone(), 99),
            past,
            freezes,
            percentile(delays, 50),
        ]
    }
}

fn row(
    c: Case,
    dirs: usize,
    base: &Trace,
    t: &Trace,
    legacy: &Trace,
    gf: &Trace,
    failures: &mut Vec<String>,
) -> String {
    let loaded = c.changing().then(|| reference(c, false, dirs));
    let comparison = loaded.as_ref().unwrap_or(legacy);
    let (i, ia, il) = direct(&base.input, &t.input);
    let (s, sa, sl) = direct(&base.sound, &t.sound);
    let (m, ma, ml) = direct(&base.mic, &t.mic);
    let delta = extra(&base.pictures, &t.pictures);
    let (mid, tail) = (percentile(delta.clone(), 50), percentile(delta, 99));
    let up = if dirs == 2 { t.files[1].0 } else { 0 };
    let gap = t.files[..dirs].iter().map(|x| x.1).max().unwrap_or(0);
    // Collect all failures so a bad seed cannot hide the rest of the matrix.
    let mut check = |ok: bool, what: &str| {
        if !ok {
            failures.push(format!("{c:?} files={dirs} {what}"));
        }
    };
    check(
        i <= 1_000 && s <= 1_000 && m <= 1_000 && t.stop <= 2_000,
        "send delay",
    );
    check(t.answer <= 50_000 + c.rtt * 1_000, "answer");
    check((t.unsent, base.unsent) == (0, 0), "drain");
    // No pressure can be acted on before it has reached the sender.
    // Count and pin those drops separately, even in the warmup interval.
    for run in [t, base] {
        check(
            run.drops[1] == run.initial_drops,
            "socket drop after feedback",
        );
    }
    if c.stress == "recover" {
        check(t.recovered_us <= super::END, "recovery");
    }
    if c.stress == "fall" {
        check(
            ia <= 2_000 && sa <= 2_000 && ma <= 2_000,
            "added arrival delay",
        );
    }
    if t.download == 0 && t.drops == [0, 0] {
        check(gap <= 1_000_000, "healthy file gap");
    }
    let mut line = format!(
        "{}-{}-{}-{}-{}-{}-{}-{}\t{}\t{dirs}",
        c.stress, c.mbps, c.fps, c.rtt, c.loss, c.queue, c.tracks, c.requested, c.seed
    );
    for value in [
        i,
        ia,
        s,
        sa,
        m,
        ma,
        il,
        sl,
        ml,
        mid,
        tail,
        t.stop,
        t.answer,
        t.answers,
        t.acks,
        t.unsent as u64,
        t.drops[0],
        t.drops[1],
        base.drops[1],
        t.initial_drops,
        base.initial_drops,
        t.files[0].0,
        up,
        gap,
        t.usb,
        t.retries,
        t.rate(),
        t.end_kbps,
        if c.stress == "recover" {
            t.recovered_us
        } else {
            0
        },
        t.hitches(),
        base.hitches(),
        t.hidden(),
        base.hidden(),
        base.rate(),
        legacy.rate(),
        legacy.hitches(),
        legacy.hidden(),
        gf.rate(),
        gf.hitches(),
        gf.hidden(),
        t.download * 8_000 / c.end(),
        base.download * 8_000 / c.end(),
        legacy.download * 8_000 / c.end(),
        t.file_kbps[0],
        t.file_kbps[1],
        comparison.file_kbps[0],
        comparison.file_kbps[1],
        comparison.download * 8_000 / c.end(),
        comparison.rate(),
        comparison.hitches(),
        comparison.hidden(),
        direct(&legacy.input, &comparison.input).1,
        direct(&legacy.sound, &comparison.sound).1,
        direct(&legacy.mic, &comparison.mic).1,
        comparison.input.iter().filter(|x| x.1.is_none()).count() as u64,
        comparison.sound.iter().filter(|x| x.1.is_none()).count() as u64,
        comparison.mic.iter().filter(|x| x.1.is_none()).count() as u64,
    ] {
        write!(line, "\t{value}").unwrap();
    }
    for (old, new) in [
        (&comparison.input, &t.input),
        (&comparison.sound, &t.sound),
        (&comparison.mic, &t.mic),
    ] {
        let delay = |s: &[Timed]| percentile(s.iter().map(|x| x.0).collect(), 99) as i64;
        let arrival = |s: &[Timed]| percentile(s.iter().filter_map(|x| x.1).collect(), 99) as i64;
        let (send, receive) = if old.is_empty() {
            (0, 0)
        } else {
            (delay(new) - delay(old), arrival(new) - arrival(old))
        };
        write!(line, "\t{send}\t{receive}").unwrap();
    }
    for (run, today) in [
        (base, legacy),
        (legacy, legacy),
        (t, comparison),
        (comparison, comparison),
    ] {
        for value in run.scores(today, c.rtt * 500) {
            write!(line, "\t{value}").unwrap();
        }
    }
    line
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut add = |stress, mbps, fps, rtt, loss, queue, tracks, requested| {
        cases.push(Case {
            stress,
            mbps,
            fps,
            rtt,
            loss,
            queue,
            tracks,
            requested,
            seed: 0,
        });
    };
    add("link", 45, 60, 2, 0, 20, 1, 50);
    add("link", 150, 120, 60, 1, 200, 1, 50);
    add("link", 900, 120, 20, 3, 200, 1, 50);
    add("link", 900, 60, 20, -3, 20, 1, 50);
    add("link", 150, 60, 60, -3, 20, 4, 50);
    add("link", 150, 120, 20, -3, 20, 1, 50);
    add("link", 150, 60, 2, -3, 20, 2, 50);
    add("link", 45, 60, 2, -1, 20, 2, 50);
    for tracks in [1, 2, 4] {
        add("link", 150, 60, 20, -3, 20, tracks, 50);
        add("link", 45, 120, 20, -3, 20, tracks, 50);
    }
    for requested in [90, 110, 150] {
        add("link", 150, 60, 20, 0, 50, 1, requested);
    }
    for mbps in [5, 10] {
        add("link", mbps, 60, 20, 0, 200, 1, 50);
    }
    for queue in [20, 200] {
        add("fall", 150, 60, 20, 0, queue, 1, 30);
    }
    add("swing", 150, 60, 20, 0, 100, 1, 30);
    add("recover", 150, 120, 2, -3, 20, 4, 50);
    add("recover", 45, 60, 60, -3, 200, 4, 50);
    add("recover", 45, 120, 20, -3, 20, 1, 50);
    for mbps in [45, 150] {
        for loss in [0, 1, -3] {
            add("cubic", mbps, 60, 20, loss, 20, 1, 50);
        }
    }
    for stress in ["small", "internet"] {
        for fps in [60, 120] {
            add(stress, 150, fps, 20, 0, 20, 1, 50);
        }
        add(stress, 900, 60, 20, 0, 20, 1, 50);
    }
    for stress in ["busy", "move", "usb", "24m", "air"] {
        add(stress, 150, 60, 20, 0, 20, 1, 50);
    }
    add("air", 900, 120, 20, 1, 20, 1, 50);
    add("page", 45, 60, 60, 0, 20, 0, 0);
    cases
}

fn table(first: u64, failures: &mut Vec<String>) -> String {
    let mut out = String::from(HEADER);
    for c in cases() {
        for seed in first..first + 2 {
            let case = Case { seed, ..c };
            let base = &Run::run(case, 0);
            let legacy = reference(case, false, 0);
            let gf = reference(case, true, 0);
            assert_eq!(base.answers, case.end() / 50_000, "{case:?}");
            if case.tracks == 0 {
                write!(
                    out,
                    "\n{}",
                    row(case, 0, base, base, &legacy, &gf, failures)
                )
                .unwrap();
                continue;
            }
            for dirs in [1, 2] {
                let t = Run::run(case, dirs);
                assert_eq!(t.answers, case.end() / 50_000, "{case:?}");
                write!(
                    out,
                    "\n{}",
                    row(case, dirs, base, &t, &legacy, &gf, failures)
                )
                .unwrap();
            }
        }
    }
    out
}

fn matrix(first: u64) {
    let mut failures = Vec::new();
    let got = table(first, &mut failures);
    if std::env::var_os("NATIVE_SIM_OTHER_SEEDS").is_some() {
        eprintln!(
            "OTHER TABLE\n{}\nEND TABLE",
            table(first + 8, &mut failures)
        );
    }
    let saved = include_str!("baseline.tsv");
    let pair = saved.lines().filter(|line| {
        line.split('\t')
            .nth(1)
            .is_some_and(|s| s == "seed" || s.parse::<u64>().unwrap() / 2 == first / 2)
    });
    if !pair.eq(got.lines()) {
        eprintln!("BEGIN TABLE\n{got}\nEND TABLE");
        failures.push("native simulation changed".into());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_01() {
    matrix(0);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_23() {
    matrix(2);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_45() {
    matrix(4);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_67() {
    matrix(6);
}

#[test]
fn paired_runs_repeat() {
    let case = cases()[0];
    let base = Run::run(case, 0);
    let legacy = reference(case, false, 0);
    let gf = reference(case, true, 0);
    let loaded = || {
        let t = Run::run(case, 2);
        for (off, on) in [
            (&base.input, &t.input),
            (&base.sound, &t.sound),
            (&base.mic, &t.mic),
        ] {
            let (send, added, missing) = direct(off, on);
            assert!(send <= 1000 && added <= 2000 && missing == 0);
        }
        let delta = extra(&base.pictures, &t.pictures);
        assert!(percentile(delta.clone(), 50) <= 300 && percentile(delta, 99) <= 2000);
        assert!(
            t.files
                .iter()
                .all(|&(share, gap)| share >= 500 && gap <= 1_000_000),
            "{:?}",
            t.files
        );
        assert!(t.stop <= 2000 && t.unsent == 0 && t.usb > 0);
        assert!(t.answer <= 50_000 + case.rtt * 1000 && t.answers == 400 && t.acks > 0);
        assert!(t.rate() >= legacy.rate());
        let quiet = base.scores(&legacy, case.rtt * 500);
        let busy = t.scores(&legacy, case.rtt * 500);
        assert!(busy[0] <= quiet[0] && busy[1] <= quiet[1]);
        assert!(t.hidden() <= legacy.hidden());
        let mut failures = Vec::new();
        let line = row(case, 2, &base, &t, &legacy, &gf, &mut failures);
        assert!(failures.is_empty(), "{failures:?}");
        line
    };
    let got = loaded();
    assert_eq!(got, loaded());
    assert!(
        include_str!("baseline.tsv").lines().any(|r| r == got),
        "{got}"
    );
}

/// Every case has eight seeds. Even a socket that loses an initial
/// burst must leave file room over the complete steady-link runs.
#[test]
fn steady_file_gaps_include_initial_reader_stalls() {
    let mut groups = std::collections::BTreeMap::new();
    let mut rows = include_str!("baseline.tsv").lines();
    let gap = rows
        .next()
        .unwrap()
        .split('\t')
        .position(|h| h == "gapMax")
        .unwrap();
    for row in rows {
        let mut fields = row.split('\t');
        let name = fields.next().unwrap();
        let seed: u32 = fields.next().unwrap().parse().unwrap();
        let files = fields.next().unwrap();
        assert!(seed < 8);
        let (seen, sum) = groups.entry((name, files)).or_insert((0_u8, 0_u64));
        assert_eq!(*seen & (1 << seed), 0);
        *seen |= 1 << seed;
        *sum += fields.nth(gap - 3).unwrap().parse::<u64>().unwrap();
    }
    for ((name, _), (seen, total)) in groups {
        assert_eq!(seen, u8::MAX, "{name}");
        if !matches!(name.split('-').next(), Some("swing" | "fall" | "cubic")) {
            assert!(total <= 8_000_000, "{name}");
        }
    }
}

#[test]
fn shared_bar_counts_hidden_and_distinguishes_slow_from_uneven() {
    let mut today = Trace::default();
    let mut native = Trace::default();
    today.tracks.push(Default::default());
    native.tracks.push(Default::default());
    for (i, d) in [Some(15_000), None, Some(21_000), Some(60_001)]
        .into_iter()
        .enumerate()
    {
        let at = i as u64 * 20_000;
        today.tracks[0].add(at, 1000, Some(10_000));
        native.tracks[0].add(at, 1000, d);
    }
    // One hidden, two over 15 ms, two changes over 5 ms, one gap of 59 ms.
    assert_eq!(native.scores(&today, 10_000), [3, 3, 60_001, 1, 1, 21_000]);
    assert_eq!(native.hitches(), 1);
}

/// Use the same 64-sample horizon as encoder_backlog. Its production
/// overlap rule uses the minimum. Here the slow tail gates only raises.
#[test]
fn slow_encoder_holds_a_climb_but_never_a_cut() {
    use crate::{native_budget::Pictures, stream_settings::Negotiated};
    use rubylight_wire::native_budget::{Budget, Path};
    use std::time::{Duration, Instant};
    let mode = Negotiated {
        bitrate_kbps: 75_000,
        fps: 60,
        packet_size: 1392,
        ..Default::default()
    };
    let period = crate::reconfigure::Mode::of(&mode).period();
    for seed in 0..8 {
        let mut rng = super::Rng::new(seed + 556);
        let mut samples = (0..64)
            .map(|_| 8_000 + rng.below(4_000))
            .collect::<Vec<_>>();
        let mut policy = Pictures::new(&mode, Instant::now());
        let mut send = Budget::new(0);
        policy.weight(0, 1);
        let mut tick = |now, mbps: u64, service| {
            let path = Path {
                measured_bps: mbps * 1_000_000,
                ..Path::default()
            };
            send.feedback(now, path);
            policy.tick(&mut send, now, path, service);
            policy.kbps(0)
        };
        let start = tick(0, 45, Duration::ZERO);
        samples[..4].fill(20_000);
        let p95 = |xs: &[u64]| Duration::from_micros(percentile(xs.to_vec(), 95));
        assert_eq!(tick(50_000, 150, p95(&samples)), start);
        let cut = tick(100_000, 20, p95(&samples));
        assert!(cut < start);
        samples[0] = 8_000;
        assert!(tick(150_000, 150, p95(&samples)) > cut);
        assert!(tick(200_000, 20, period) < start);
        assert!(tick(250_000, 150, period) > cut);
    }
}
