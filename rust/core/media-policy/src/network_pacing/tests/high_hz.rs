//! High-Hz (>120 fps) burst pacing tests folded from `pacing_high_hz.rs`.

use super::*;
use crate::framegen::Rate;

const DATAGRAMS: [usize; 4] = [576, 1024, 1408, 1452];
const RATES: [u64; 9] = [
    0,
    1,
    1_000_000,
    20_000_000,
    150_000_000,
    800_000_000,
    2_500_000_000,
    10_000_000_000,
    u64::MAX,
];
const MAXIMA: [usize; 5] = [1, 1024, 4096, 16 * 1024, 64 * 1024];
const FRAMES: [u32; 6] = [0, 1, 7, 8, 9, 100_000];

fn period(millihz: u32) -> Duration {
    Rate(millihz).period()
}

fn periods_up_to_120() -> Vec<Duration> {
    let mut periods: Vec<Duration> = [
        1_000, 24_000, 30_000, 50_000, 59_940, 60_000, 72_000, 90_000, 100_000, 119_880, 120_000,
    ]
    .into_iter()
    .map(period)
    .collect();
    periods.push(Duration::from_secs_f64(1. / 120.));
    periods.push(Duration::ZERO);
    periods.push(Duration::from_secs(1));
    periods
}

#[test]
fn at_120_fps_and_below_every_batch_is_as_before() {
    for period in periods_up_to_120() {
        assert!(!above_120_fps(period), "{period:?}");
        assert_eq!(batch_window(period), BATCH_WINDOW);
        for bps in RATES {
            for datagram in DATAGRAMS {
                for ipv6 in [false, true] {
                    for maximum in MAXIMA {
                        assert_eq!(
                            batch_payload_limit_for_period(bps, datagram, ipv6, maximum, period),
                            batch_payload_limit(bps, datagram, ipv6, maximum),
                            "{period:?} {bps} {datagram} {ipv6} {maximum}"
                        );
                        for frame in FRAMES {
                            assert_eq!(
                                startup_batch_payload_limit_for_period(
                                    frame, bps, datagram, ipv6, maximum, period
                                ),
                                startup_batch_payload_limit(frame, bps, datagram, ipv6, maximum),
                                "{period:?} {frame} {bps} {datagram} {ipv6} {maximum}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn above_120_fps_is_any_faster_rate() {
    for millihz in [
        120_001, 121_000, 144_000, 165_000, 240_000, 480_000, 1_000_000,
    ] {
        assert!(above_120_fps(period(millihz)), "{millihz}");
    }
}

#[test]
fn a_batch_holds_a_quarter_frame_once_that_is_under_a_millisecond() {
    assert_eq!(batch_window(period(144_000)), BATCH_WINDOW);
    assert_eq!(batch_window(period(240_000)), BATCH_WINDOW);
    assert_eq!(
        batch_window(period(480_000)),
        Duration::from_nanos(2_083_333 / 4)
    );
    assert_eq!(batch_window(period(1_000_000)), Duration::from_micros(250));
    let limit = |millihz| {
        batch_payload_limit_for_period(200_000_000, 1408, false, 1 << 20, period(millihz))
    };
    assert_eq!(limit(120_000), 16 * 1408);
    assert_eq!(limit(240_000), 16 * 1408);
    assert_eq!(limit(480_000), 8 * 1408);
    assert_eq!(limit(1_000_000), 4 * 1408);
}

#[test]
fn a_faster_stream_never_sends_a_bigger_batch() {
    for millihz in [
        121_000, 144_000, 240_000, 360_000, 480_000, 500_000, 1_000_000,
    ] {
        for bps in RATES {
            for datagram in DATAGRAMS {
                for maximum in MAXIMA {
                    let scaled = batch_payload_limit_for_period(
                        bps,
                        datagram,
                        true,
                        maximum,
                        period(millihz),
                    );
                    let fixed = batch_payload_limit(bps, datagram, true, maximum);
                    assert!(
                        scaled <= fixed.max(datagram),
                        "{millihz} {bps} {datagram} {maximum}"
                    );
                    assert!(scaled >= datagram, "one datagram at least");
                }
            }
        }
    }
}

#[test]
fn the_first_frames_keep_their_start_up_cap_at_high_rates() {
    let at = |frame| {
        startup_batch_payload_limit_for_period(
            frame,
            10_000_000_000,
            1408,
            false,
            64 * 1024,
            period(480_000),
        )
    };
    assert!(at(1) <= STARTUP_BATCH_CAP_BYTES);
    assert_eq!(at(0), at(STARTUP_BATCH_FRAMES + 1));
}
