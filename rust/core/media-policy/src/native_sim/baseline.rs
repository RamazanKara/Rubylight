//! Run with cargo test --profile fixture -p butterpollo-media-policy --locked --lib
//! native_sim::baseline::matrix -- --ignored --nocapture. All times are us.
//! Compare matching handoffs, including a loss count alongside the delay of pairs
//! received in both runs. Nearest rank, worst positive added delay (never a ratio
//! of percentiles). File goodput is per mille of residual wire capacity.

use super::{Case, Run, Trace};
use std::fmt::Write;

const HEADER: &str = "case\tfiles\tinput99\tinput+99\tsound99\tsound+99\tpic+50\tpic+99\tstopMax\tunsent\trouter\tsocket\tdownPm\tupPm\tgapMax\tusb\tretry\tkbps\tlate\tlost\trefKbps\trefLate\trefLost\tinputLost\tsoundLost\tbaseLost\tmic99\tmic+99\tmicLost\tbusyInputSend\tbusyInputArrival\tbusySoundSend\tbusySoundArrival";

fn percentile(mut values: Vec<u64>, p: usize) -> u64 {
    if values.is_empty() {
        return u64::MAX;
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

fn direct(base: &[Timed], loaded: &[Timed]) -> (u64, u64, usize) {
    let delays = |s: &[Timed]| s.iter().map(|x| x.1).collect::<Vec<_>>();
    (
        percentile(loaded.iter().map(|x| x.0).collect(), 99),
        percentile(extra(&delays(base), &delays(loaded)), 99),
        loaded.iter().filter(|x| x.1.is_none()).count(),
    )
}

fn row(c: Case, dirs: usize, base: &Trace, t: &Trace, legacy: &Trace) -> String {
    let (i, ia, il) = direct(&base.input, &t.input);
    let (s, sa, sl) = direct(&base.sound, &t.sound);
    let (m, ma, ml) = direct(&base.mic, &t.mic);
    let delta = extra(&base.pictures, &t.pictures);
    let (mid, tail) = (percentile(delta.clone(), 50), percentile(delta, 99));
    let up = if dirs == 2 { t.files[1].0 } else { 0 };
    let gap = t.files[..dirs].iter().map(|x| x.1).max().unwrap();
    let q = &t.quality;
    let mut line = format!(
        "{}-{}-{}-{}-{}-{}-{}\t{dirs}",
        c.stress, c.mbps, c.fps, c.rtt, c.loss, c.queue, c.tracks
    );
    for value in [
        i,
        ia,
        s,
        sa,
        mid,
        tail,
        t.stop,
        t.unsent as u64,
        t.drops[0],
        t.drops[1],
        t.files[0].0,
        up,
        gap,
        t.usb,
        t.retries,
        q.mean(),
        q.late,
        q.lost,
        legacy.quality.mean(),
        legacy.quality.late,
        legacy.quality.lost,
        il as u64,
        sl as u64,
        base.quality.lost,
        m,
        ma,
        ml as u64,
    ] {
        write!(line, "\t{value}").unwrap();
    }
    // Signed p99 changes against today's direct senders with the same CPU.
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
    for mbps in [45, 150, 900] {
        for fps in [60, 120] {
            for rtt in [2, 20, 60] {
                for loss in [0, 1, -1, 3, -3] {
                    for queue in [20, 200] {
                        for tracks in [1, 2, 4] {
                            cases.push(Case {
                                mbps,
                                fps,
                                rtt,
                                loss,
                                queue,
                                tracks,
                                stress: "link",
                            });
                        }
                    }
                }
            }
            for stress in ["busy", "small", "move", "air", "cubic", "24m"] {
                for loss in [0, 1, -3] {
                    cases.push(Case {
                        mbps,
                        fps,
                        rtt: 20,
                        loss,
                        queue: 20,
                        tracks: 1,
                        stress,
                    });
                }
            }
        }
    }
    cases
}

fn table() -> String {
    let mut out = String::from(HEADER);
    for case in cases() {
        let legacy = if case.tracks == 1 {
            case.legacy()
        } else {
            Trace::default()
        };
        let base = Run::run(case, 0);
        for dirs in [1, 2] {
            let t = Run::run(case, dirs);
            write!(out, "\n{}", row(case, dirs, &base, &t, &legacy)).unwrap();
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
    let legacy = case.legacy();
    let loaded = || {
        let t = Run::run(case, 2);
        for (off, on) in [
            (&base.input, &t.input),
            (&base.sound, &t.sound),
            (&base.mic, &t.mic),
        ] {
            let (send, added, missing) = direct(off, on);
            assert!(send <= 1_000 && added <= 2_000 && missing == 0);
        }
        let delta = extra(&base.pictures, &t.pictures);
        assert!(percentile(delta.clone(), 50) <= 300 && percentile(delta, 99) <= 2_000);
        assert!(
            t.files
                .iter()
                .all(|&(share, gap)| share >= 500 && gap <= 1_000_000)
        );
        assert!(t.stop <= 2_000 && t.unsent == 0 && t.usb > 0);
        assert!(t.quality.mean() >= legacy.quality.mean());
        assert!(t.quality.late <= legacy.quality.late && t.quality.lost <= legacy.quality.lost);
        row(case, 2, &base, &t, &legacy)
    };
    let got = loaded();
    assert_eq!(got, loaded());
    assert!(
        include_str!("baseline.tsv").lines().any(|r| r == got),
        "{got}"
    );
}
