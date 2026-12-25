//! Tests of the copy test's judgement and words.
use super::*;

/// Idle and busy milliseconds of copy engine, compute queue and D3D11, the same at every size. The
/// 3D queue of D3D12 does as D3D11 does, and the card works half of each time.
fn report(idle: [f64; 3], busy: [f64; 3], load: [f64; 3]) -> Report {
    let mut rows = vec![];
    for size in Size::ALL {
        let row = |busy, way, time, load| Row {
            size,
            busy,
            way,
            times: vec![time; 100],
            gpu: vec![time / 2.; 100],
            load,
        };
        rows.push(row(true, None, f64::NAN, Some(100.)));
        for (i, way) in Way::ALL.into_iter().enumerate() {
            let i = i.min(2);
            rows.push(row(false, Some(way), idle[i], None));
            rows.push(row(true, Some(way), busy[i], Some(load[i])));
        }
    }
    Report {
        pc: "A card 1002:7550, driver 1.2.3.4, Windows 26200".into(),
        rows,
    }
}
const GOOD: [[f64; 3]; 3] = [[12., 3., 3.], [2., 3., 20.], [99., 98., 97.]];

#[test]
fn a_percentile_is_a_measured_value() {
    let times: Vec<f64> = (1..=200).rev().map(f64::from).collect();
    assert_eq!(percentile(&times, 50), 100.);
    assert_eq!(percentile(&times, 99), 198.);
    assert_eq!(percentile(&[7.], 99), 7.);
    assert!(percentile(&[], 50).is_nan());
}

#[test]
fn a_faster_queue_that_spares_the_game_helps() {
    let good = report(GOOD[0], GOOD[1], GOOD[2]);
    assert!(good.verdict().helps());
    assert!(good.words().contains("the compute queue would help"));
}

#[test]
fn each_limit_alone_takes_the_good_result_away() {
    let verdict = |idle, busy, load| report(idle, busy, load).verdict();
    let all = verdict(GOOD[0], GOOD[1], GOOD[2]);
    // Not a fifth faster than the copy engine.
    let slow = verdict([3.5, 3., 3.], GOOD[1], GOOD[2]);
    assert_eq!(
        slow,
        Verdict {
            faster: false,
            ..all
        }
    );
    // Slower than the way of today by more than 0.3 ms.
    let behind = verdict([12., 3.4, 3.], GOOD[1], GOOD[2]);
    assert_eq!(
        behind,
        Verdict {
            no_slower_than_today: false,
            ..all
        }
    );
    // Keeps 13 of the 18 ms that the copy engine gains: less than three quarters.
    let waits = verdict(GOOD[0], [2., 7., 20.], GOOD[2]);
    assert_eq!(
        waits,
        Verdict {
            keeps_the_gain: false,
            ..all
        }
    );
    // The game runs at 96 % where the copy engine leaves it 99 %.
    let greedy = verdict(GOOD[0], GOOD[1], [99., 96., 97.]);
    assert_eq!(
        greedy,
        Verdict {
            spares_the_game: false,
            ..all
        }
    );
    for other in [slow, behind, waits, greedy] {
        assert!(!other.helps());
        assert!(!other.sentence().contains("would help."));
    }
}

#[test]
fn missing_figures_never_pass() {
    let none = Report {
        pc: String::new(),
        rows: vec![],
    };
    let verdict = none.verdict();
    assert!(!verdict.faster && !verdict.no_slower_than_today);
    assert!(!verdict.keeps_the_gain && !verdict.spares_the_game);
}

#[test]
fn the_line_to_paste_holds_every_figure_and_stays_one_line() {
    let line = report(GOOD[0], GOOD[1], GOOD[2]).line();
    let sizes = |figures: &str| {
        ["15MB", "33MB", "66MB", "66MBown"]
            .map(|size| format!(" {size} {figures}"))
            .concat()
    };
    let idle = sizes("12.00/12.00/6.00 3.00/3.00/1.50 3.00/3.00/1.50 3.00/3.00/1.50");
    let busy = sizes("2.00/2.00/1.00 3.00/3.00/1.50 20.00/20.00/10.00 20.00/20.00/10.00");
    let game = " 99.0 98.0 97.0 97.0".repeat(4);
    assert_eq!(
        line,
        format!(
            "copytest2 | A card 1002:7550, driver 1.2.3.4, Windows 26200 | idle{idle} | busy{busy} | game{game} | helps"
        )
    );
}
