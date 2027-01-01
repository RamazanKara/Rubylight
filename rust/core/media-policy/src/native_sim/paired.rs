//! Judge file cost per link and direction over the same 16 seeds. Bootstrap
//! paired changes in per-run picture percentiles, not percentiles of per-frame
//! changes. The null shifts one existing answer by one tick per second.

use super::super::Rng;
use std::{collections::BTreeMap, fmt::Write};

const SEEDS: usize = 16;
const DRAWS: usize = 10_000;

#[derive(Clone, Copy, Default)]
struct Metrics {
    hidden: u64,
    p50: i64,
    p99: i64,
}

fn median(values: &mut [i64; SEEDS]) -> f64 {
    values.sort_unstable();
    (values[SEEDS / 2 - 1] + values[SEEDS / 2]) as f64 / 2.0
}

fn verdict(low: f64, high: f64, limit: f64) -> &'static str {
    if low > limit {
        "worse"
    } else if high > limit {
        "not shown"
    } else {
        "within"
    }
}

fn compare(out: &mut String, base: &[Metrics; SEEDS], loaded: &[Metrics; SEEDS]) {
    let count = |runs: &[Metrics; SEEDS]| runs.iter().map(|r| r.hidden).sum::<u64>();
    let (a, b) = (count(base), count(loaded));
    let lost = if 100 * b.saturating_sub(a) > (a * 2).max(200) {
        "worse"
    } else {
        "within"
    };
    write!(out, "\t{a}\t{b}\t{lost}").unwrap();
    let tail_limit = (median(&mut base.map(|r| r.p99)) * 0.05).max(2_000.0);
    for (tail, limit) in [(false, 500.0), (true, tail_limit)] {
        let changes: [i64; SEEDS] = std::array::from_fn(|i| {
            if tail {
                loaded[i].p99 - base[i].p99
            } else {
                loaded[i].p50 - base[i].p50
            }
        });
        let mut rng = Rng::new(556);
        let mut samples: Vec<_> = (0..DRAWS)
            .map(|_| {
                median(&mut std::array::from_fn(|_| {
                    changes[rng.below(SEEDS as u64) as usize]
                }))
            })
            .collect();
        samples.sort_unstable_by(f64::total_cmp);
        let low = samples[DRAWS / 40 - 1];
        let high = samples[DRAWS * 39 / 40 - 1];
        let mut sorted = changes;
        let point = median(&mut sorted);
        let grade = verdict(low, high, limit);
        write!(out, "\t{point}\t{low}\t{high}\t{limit:.3}\t{grade}").unwrap();
    }
}

fn paired(saved: [&str; 2]) -> String {
    let mut groups = BTreeMap::new();
    for data in saved {
        let mut lines = data.lines();
        let columns: Vec<_> = lines.next().unwrap().split('\t').collect();
        let column = |name| columns.iter().position(|&s| s == name).unwrap();
        for row in lines {
            let fields: Vec<_> = row.split('\t').collect();
            let files = fields[column("files")];
            if files == "0" {
                continue;
            }
            let seed = fields[column("seed")].parse::<usize>().unwrap();
            let key = (fields[0], files);
            let (seen, data) = groups
                .entry(key)
                .or_insert((0_u16, [[Metrics::default(); SEEDS]; 3]));
            assert!(
                seed < SEEDS && *seen & (1 << seed) == 0,
                "{key:?} seed {seed}"
            );
            *seen |= 1 << seed;
            for (dst, [hidden, p50, p99]) in data.iter_mut().zip([
                ["baseHidden", "baseMedian", "baseP99"],
                ["hidden", "fileMedian", "fileP99"],
                ["nullHidden", "nullMedian", "nullP99"],
            ]) {
                dst[seed] = Metrics {
                    hidden: fields[column(hidden)].parse().unwrap(),
                    p50: fields[column(p50)].parse().unwrap(),
                    p99: fields[column(p99)].parse().unwrap(),
                };
            }
        }
    }
    assert_eq!(groups.len(), 43 * 2);
    let mut out = String::from(
        "case\tfiles\trun\tbaseHidden\thidden\tloss\tp50\tlow50\thigh50\tlimit50\tgrade50\tp99\tlow99\thigh99\tlimit99\tgrade99\n",
    );
    for ((name, files), (seen, [base, loaded, null])) in groups {
        assert_eq!(seen, u16::MAX, "{name}");
        write!(out, "{name}\t{files}\tfile").unwrap();
        compare(&mut out, &base, &loaded);
        out.push('\n');
        if files == "1" {
            write!(out, "{name}\t0\tnull").unwrap();
            compare(&mut out, &base, &null);
            out.push('\n');
        }
    }
    out
}

#[test]
fn picture_cost_and_noise_by_seed() {
    let got = paired([include_str!("baseline.tsv"), include_str!("holdout.tsv")]);
    if got != include_str!("paired.tsv") {
        eprintln!("BEGIN PAIRED\n{got}END PAIRED");
        panic!("paired measurements changed");
    }
}

#[test]
fn an_interval_crossing_the_limit_does_not_decide_it() {
    assert_eq!(verdict(500.0, 501.0, 500.0), "not shown");
    assert_eq!(verdict(501.0, 501.0, 500.0), "worse");
    assert_eq!(verdict(-100.0, 500.0, 500.0), "within");
}
