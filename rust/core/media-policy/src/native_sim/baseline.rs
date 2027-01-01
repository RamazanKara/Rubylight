//! Twenty-second gates. Durations are microseconds. Compare the same handoffs
//! in each pair and keep losses separate. See README.md for the table.

use super::{Case, LATE_US, Run, Trace, direct::reference};
use std::fmt::Write;

const HEADER: &str = "case\tseed\tfiles\tinput99\tinput+99\tsound99\tsound+99\tmic99\tmic+99\tinputLost\tsoundLost\tmicLost\tpic+50\tpic+99\tstopMax\tanswerMax\tanswers\tacks\tunsent\trouter\tsocket\tbaseSocket\tinitialSocket\tbaseInitialSocket\tdownPm\tupPm\tgapMax\tusb\tkbps\tendKbps\trecoverUs\thidden\tbaseHidden\tbaseKbps\ttcpKbps\tbaseTcpKbps\tdownKbps\tupKbps\ttcpDownKbps\ttcpUpKbps\ttcpForeignKbps\ttcpVideoKbps\ttcpHidden\ttcpInput+99\ttcpSound+99\ttcpMic+99\ttcpInputLost\ttcpSoundLost\ttcpMicLost\tdeltaInputSend\tdeltaInputArrival\tdeltaSoundSend\tdeltaSoundArrival\tdeltaMicSend\tdeltaMicArrival\tbaseLate\tbaseUneven\tbaseP99\tbasePast50\tbaseFreezes\tbaseMedian\tfileLate\tfileUneven\tfileP99\tfilePast50\tfileFreezes\tfileMedian\ttcpLate\ttcpUneven\ttcpP99\ttcpPast50\ttcpFreezes\ttcpMedian\tlater\tpic+max\tnewHidden\tpostDrops\tbasePostDrops\thealthyGap\tnullHidden\tnullMedian\tnullP99\tjointHealthyGap";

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

/// Longest continuous healthy part of any delivery gap of at least one
/// report interval. Keep the opportunity seen without files separately,
/// including a gap where adding files put the loaded sender under pressure.
fn healthy_gap(base: &Trace, t: &Trace, dirs: usize) -> (u64, u64) {
    use super::INTERVAL;
    let (mut longest, mut joint) = (0, 0);
    for side in 0..dirs {
        for &(from, until) in &t.gaps[side] {
            let (mut start, mut both) = (from, from);
            for bin in from / INTERVAL..until.div_ceil(INTERVAL) {
                let Some(healthy) = base.healthy.get(bin as usize) else {
                    break;
                };
                let end = until.min((bin + 1) * INTERVAL);
                if healthy[side] {
                    longest = longest.max(end - start);
                } else {
                    start = end;
                }
                if healthy[side] && t.healthy[bin as usize][side] {
                    joint = joint.max(end - both);
                } else {
                    both = end;
                }
            }
        }
    }
    (longest, joint)
}

fn row(
    c: Case,
    dirs: usize,
    base: &Trace,
    t: &Trace,
    legacy: &Trace,
    null: &Trace,
    failures: &mut Vec<String>,
) -> String {
    let loaded = c.changing().then(|| reference(c, dirs));
    let comparison = loaded.as_ref().unwrap_or(legacy);
    let (i, ia, il) = direct(&base.input, &t.input);
    let (s, sa, sl) = direct(&base.sound, &t.sound);
    let (m, ma, ml) = direct(&base.mic, &t.mic);
    let delta = extra(&base.pictures, &t.pictures);
    let later = delta.iter().filter(|&&d| d > 0).count();
    let worst = delta.iter().max().copied().unwrap_or(0);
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
    // The current sender can lose packets at a stalled reader all by
    // itself. Charge any increase to the file, including its return ACKs.
    let drops = t.drops[1] - t.initial_drops;
    let base_drops = base.drops[1] - base.initial_drops;
    check(drops <= base_drops, "added socket drops after feedback");
    let (healthy, joint) = healthy_gap(base, t, dirs);
    check(joint <= 1_000_000, "healthy file gap");
    if t.download == 0 && t.drops == [0, 0] {
        check(healthy <= 1_000_000, "missed file-free opportunity");
    }
    if dirs == 1 && c.stress == "24m" {
        check(t.file_kbps[0] >= 12_000, "half the offered download");
    }
    if dirs == 1 && matches!(c.stress, "move" | "usb") {
        check(t.files[0].0 >= 500, "half the residual download");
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
        t.rate(),
        t.end_kbps,
        if c.stress == "recover" {
            t.recovered_us
        } else {
            0
        },
        t.hidden(),
        base.hidden(),
        base.rate(),
        t.download * 8_000 / c.end(),
        base.download * 8_000 / c.end(),
        t.file_kbps[0],
        t.file_kbps[1],
        comparison.file_kbps[0],
        comparison.file_kbps[1],
        comparison.download * 8_000 / c.end(),
        comparison.rate(),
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
    for (run, today) in [(base, legacy), (t, comparison), (comparison, comparison)] {
        for value in run.scores(today, c.rtt * 500) {
            write!(line, "\t{value}").unwrap();
        }
    }
    let missing = base
        .pictures
        .iter()
        .zip(&t.pictures)
        .filter(|(off, on)| off.is_some() && on.is_none())
        .count();
    let scores = null.scores(legacy, c.rtt * 500);
    write!(
        line,
        "\t{later}\t{worst}\t{missing}\t{drops}\t{base_drops}\t{healthy}\t{}\t{}\t{}\t{joint}",
        null.hidden(),
        scores[5],
        scores[2]
    )
    .unwrap();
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
            let legacy = reference(case, 0);
            assert_eq!(base.tracks, legacy.tracks, "{case:?}");
            assert_eq!(base.pictures, legacy.pictures, "{case:?}");
            assert_eq!(base.end_kbps, legacy.end_kbps, "{case:?}");
            assert_eq!(base.input, legacy.input, "{case:?}");
            assert_eq!(base.sound, legacy.sound, "{case:?}");
            assert_eq!(base.mic, legacy.mic, "{case:?}");
            let null = Run::simulate(case, 0, super::Sender::Null);
            assert_eq!(base.answers, null.answers, "{case:?}");
            assert_eq!(base.answers, case.end() / 50_000, "{case:?}");
            if case.tracks == 0 {
                write!(
                    out,
                    "\n{}",
                    row(case, 0, base, base, &legacy, &null, failures)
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
                    row(case, dirs, base, &t, &legacy, &null, failures)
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
    let saved = if first < 8 {
        include_str!("baseline.tsv")
    } else {
        include_str!("holdout.tsv")
    };
    let pair = saved.lines().filter(|line| {
        line.split('\t')
            .nth(1)
            .is_some_and(|s| s == "seed" || s.parse::<u64>().unwrap() / 2 == first / 2)
    });
    if !pair.eq(got.lines()) {
        let label = if first < 8 { "BEGIN" } else { "OTHER" };
        eprintln!("{label} TABLE\n{got}\nEND TABLE");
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
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_89() {
    matrix(8);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_10_11() {
    matrix(10);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_12_13() {
    matrix(12);
}
#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix_14_15() {
    matrix(14);
}

#[test]
fn paired_runs_repeat() {
    let case = cases()[0];
    let base = Run::run(case, 0);
    let legacy = reference(case, 0);
    let null = Run::simulate(case, 0, super::Sender::Null);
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
        let line = row(case, 2, &base, &t, &legacy, &null, &mut failures);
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

#[test]
fn stalls_do_not_hide_a_long_healthy_gap() {
    let mut off = Trace {
        healthy: vec![[true; 2]; 60],
        ..Trace::default()
    };
    let mut on = Trace {
        healthy: off.healthy.clone(),
        ..Trace::default()
    };
    on.gaps[0].push((1_000, 2_500_001));
    assert_eq!(healthy_gap(&off, &on, 1), (2_499_001, 2_499_001));
    for bin in &mut off.healthy[10..30] {
        bin[0] = false;
    }
    assert_eq!(healthy_gap(&off, &on, 1), (1_000_001, 1_000_001));
    on.healthy[30][0] = false;
    assert_eq!(healthy_gap(&off, &on, 1), (1_000_001, 950_001));
    on.gaps[1].push((0, 2_100_000));
    assert_eq!(healthy_gap(&off, &on, 2), (2_100_000, 2_100_000));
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
}

#[test]
fn clean_downloads_use_half_the_spare_capacity_without_an_upload() {
    for seed in 0..16 {
        let c = Case {
            stress: "link",
            mbps: 150,
            fps: 60,
            rtt: 20,
            loss: 0,
            queue: 20,
            tracks: 1,
            requested: 50,
            seed,
        };
        let t = Run::run(c, 1);
        assert!(
            t.files[0].0 >= 500,
            "{c:?} {:?} kbps, {} per mille",
            t.file_kbps,
            t.files[0].0
        );
    }
}
