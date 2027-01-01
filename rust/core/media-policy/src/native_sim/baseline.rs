//! Twenty-second gates. Durations are microseconds. Compare the same handoffs
//! in each pair and keep losses separate. See README.md for the table.

use super::{Case, Run, Trace};
use std::fmt::Write;

const HEADER: &str = "case\tseed\tfiles\tinput99\tinput+99\tsound99\tsound+99\tmic99\tmic+99\tinputLost\tsoundLost\tmicLost\tpic+50\tpic+99\tstopMax\tanswerMax\tanswers\tacks\tunsent\trouter\tsocket\tdownPm\tupPm\tgapMax\tusb\tretry\tkbps\tendKbps\trecoverUs\thitches\tbaseHitches\tseedMax\thidden\tbaseHidden\tbaseKbps\trefKbps\trefHitches\trefHidden\tgf16Kbps\tgf16Hitches\tgf16Hidden\ttcpKbps\tbaseTcpKbps\trefTcpKbps\tbusyInputSend\tbusyInputArrival\tbusySoundSend\tbusySoundArrival";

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
}

fn row(
    c: Case,
    dirs: usize,
    base: &Trace,
    seed_max: u64,
    t: &Trace,
    legacy: &Trace,
    gf: &Trace,
) -> String {
    let (i, ia, il) = direct(&base.input, &t.input);
    let (s, sa, sl) = direct(&base.sound, &t.sound);
    let (m, ma, ml) = direct(&base.mic, &t.mic);
    let delta = extra(&base.pictures, &t.pictures);
    let (mid, tail) = (percentile(delta.clone(), 50), percentile(delta, 99));
    let up = if dirs == 2 { t.files[1].0 } else { 0 };
    let gap = t.files[..dirs].iter().map(|x| x.1).max().unwrap_or(0);
    assert!(
        i <= 1_000 && s <= 1_000 && m <= 1_000 && t.stop <= 2_000,
        "{c:?}"
    );
    assert!(t.answer <= 50_000 + c.rtt * 1_000, "{c:?}");
    assert_eq!((t.unsent, t.drops[1]), (0, 0), "{c:?}");
    if c.stress == "recover" {
        assert!(t.recovered_us <= super::END, "{c:?}");
    }
    if c.stress == "fall" {
        assert!(ia <= 2_000 && sa <= 2_000 && ma <= 2_000, "{c:?}");
    }
    if t.download == 0 && t.drops[0] == 0 {
        assert!(gap <= 1_000_000, "{c:?}");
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
        seed_max,
        t.hidden(),
        base.hidden(),
        base.rate(),
        legacy.quality.mean(),
        legacy.quality.hitches(),
        legacy.quality.hidden,
        gf.quality.mean(),
        gf.quality.hitches(),
        gf.quality.hidden,
        t.download * 8_000 / c.end(),
        base.download * 8_000 / c.end(),
        legacy.download * 8_000 / c.end(),
    ] {
        write!(line, "\t{value}").unwrap();
    }
    for (old, new) in [(&legacy.input, &t.input), (&legacy.sound, &t.sound)] {
        let delay = |s: &[Timed]| percentile(s.iter().map(|x| x.0).collect(), 99) as i64;
        let arrival = |s: &[Timed]| percentile(s.iter().filter_map(|x| x.1).collect(), 99) as i64;
        let (send, receive) = if old.is_empty() {
            (0, 0)
        } else {
            (delay(new) - delay(old), arrival(new) - arrival(old))
        };
        write!(line, "\t{send}\t{receive}").unwrap();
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

fn table() -> String {
    let mut out = String::from(HEADER);
    for c in cases() {
        let pair = [c, Case { seed: 1, ..c }];
        let bases = pair.map(|case| Run::run(case, 0));
        let maximum = bases.iter().map(Trace::hitches).max().unwrap();
        for (case, base) in pair.into_iter().zip(&bases) {
            let reference = |gf| {
                if case.tracks == 1 {
                    case.legacy(gf)
                } else {
                    Trace::default()
                }
            };
            let (legacy, gf) = (reference(false), reference(true));
            assert_eq!(base.answers, case.end() / 50_000, "{case:?}");
            if case.tracks == 0 {
                write!(out, "\n{}", row(case, 0, base, maximum, base, &legacy, &gf)).unwrap();
                continue;
            }
            for dirs in [1, 2] {
                let t = Run::run(case, dirs);
                assert_eq!(t.answers, case.end() / 50_000, "{case:?}");
                write!(
                    out,
                    "\n{}",
                    row(case, dirs, base, maximum, &t, &legacy, &gf)
                )
                .unwrap();
            }
        }
    }
    out
}

#[test]
#[ignore = "the full matrix runs with --profile fixture"]
fn matrix() {
    let got = table();
    let saved = include_str!("baseline.tsv");
    if !saved.lines().eq(got.lines()) {
        eprintln!("BEGIN TABLE\n{got}\nEND TABLE");
        panic!("native simulation changed");
    }
}

#[test]
fn paired_runs_repeat() {
    let case = cases()[0];
    let base = Run::run(case, 0);
    let legacy = case.legacy(false);
    let gf = case.legacy(true);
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
        assert!(t.rate() >= legacy.quality.mean());
        assert!(t.hitches() <= base.hitches() && t.hidden() <= legacy.quality.hidden);
        row(case, 2, &base, base.hitches(), &t, &legacy, &gf)
    };
    let got = loaded();
    assert_eq!(got, loaded());
    assert!(
        include_str!("baseline.tsv").lines().any(|r| r == got),
        "{got}"
    );
}
