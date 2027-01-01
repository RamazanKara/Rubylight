//! Host recorder contracts.
use super::{archive::*, capture::*};
use butterpollo_session::session::timing_report::Sample;
use rubylight_native_api::timing_report::*;
use std::time::{Duration, Instant};

fn sample(start: Instant, at: i64, wire: u32) -> Sample {
    Sample {
        wire,
        epoch: 1,
        path: 0,
        clock: start,
        at: start + Duration::from_micros(at as u64),
        first: None,
        stamps: None,
        rtp: None,
        bytes: 1024,
        kind: 2,
        abandoned: false,
        shards: None,
    }
}

#[test]
fn timing_report_rolling_boundary_wrap_epoch_and_stop() {
    let start = Instant::now();
    let mut w = Window::new(start);
    for (i, t) in [0, 1, WINDOW_US, WINDOW_US + 1].into_iter().enumerate() {
        w.add(sample(start, t, u32::MAX.wrapping_add(i as u32)), false);
    }
    assert_eq!(w.rows.len(), 3);
    assert_eq!(w.rows.front().unwrap().1.picture, 1);
    let mut next = sample(start, WINDOW_US + 2, 1);
    next.epoch += 1;
    w.add(next, false);
    assert_eq!(w.rows.back().unwrap().1.segment, 1);
    assert_eq!(w.rows.back().unwrap().1.picture, 0);
    w.expire(DEADLINE_US);
    assert!(w.rows.is_empty());
}

#[test]
fn timing_report_bytes_per_minute_and_privacy() {
    for fps in [60, 240] {
        let mut w = Window::new(Instant::now());
        let mut upload = Upload::default();
        for picture in 0..60 * fps {
            let at = picture * 1_000_000 / fps;
            let h = Host {
                picture,
                outcome: 1,
                game_us: Some(at),
                source: Some(2),
                present_us: Some(at + 100),
                acquired_us: Some(at + 150),
                published_us: Some(at + 200),
                claimed_us: Some(at + 300),
                submitted_us: Some(at + 400),
                first_unit_us: Some(at + 500),
                encoded_us: Some(at + 800),
                packetized_us: Some(at + 550),
                prepared_us: Some(at + 600),
                first_sent_us: Some(at + 600),
                last_sent_us: Some(at + 1000),
                bytes: Some(32000),
                kind: Some(2),
                early_blocks: Some(1),
                data: Some(24),
                parity: Some(5),
                ..Default::default()
            };
            w.rows.push_back((at, h));
            upload.pictures.push(Device {
                picture,
                outcome: 1,
                first_packet_us: Some(at + 1500),
                assembled_us: Some(at + 2000),
                decoder_in_us: Some(at + 2020),
                decoder_out_us: Some(at + 3000),
                target_us: Some(at + 4000),
                release_us: Some(at + 3900),
                handoff_us: Some(at + 4000),
                render_us: Some(at + 4050),
                queue: Some(1),
                repaired: Some(0),
                missing: Some(0),
                evidence: Some(1),
                ..Default::default()
            });
        }
        for i in 0..60 {
            let row = Second {
                at_us: i * 1_000_000,
                width: Some(1920),
                height: Some(1080),
                rate_mhz: Some(fps * 1000),
                sent: Some(fps),
                ..Default::default()
            };
            w.seconds.push_back(row);
            upload.seconds.push(Second { side: 1, ..row });
            for j in 0..4 {
                upload.clocks.push(Clock {
                    at_us: row.at_us + j * 250000,
                    rtt_us: 1000,
                    uncertainty_us: 500,
                    ..Default::default()
                });
            }
        }
        let bytes = build(&w, Some(&upload), Meta::default()).unwrap();
        println!("fps={fps} bytes/minute={}", bytes.len());
        assert!(bytes.len() < ZIP_BYTES);
        assert_eq!(bytes, build(&w, Some(&upload), Meta::default()).unwrap());
        if let Some(dir) = std::env::var_os("TIMING_FIXTURE_DIR") {
            std::fs::write(std::path::Path::new(&dir).join(format!("{fps}.zip")), bytes).unwrap();
        }
    }
}
