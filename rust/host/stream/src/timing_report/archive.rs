//! Stored, fixed-metadata ZIP built in private memory. A failed build never
//! exposes a partial archive or touches the host's logs or shared folders.
use super::capture::Window;
use anyhow::{Result, ensure};
use rubylight_native_api::timing_report::*;
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

pub use butterpollo_session::session::timing_report::Upload;

#[derive(Default, Clone, Copy)]
pub struct Meta {
    pub connection: u8,
    pub resumed: bool,
    pub stop: u8,
    pub partial: u8,
    pub elapsed: i64,
    pub overflow: u64,
    #[cfg(test)]
    pub fail_allocation: bool,
}

type Key = (i64, i64);

/// Keep only whole lines. Count backwards to favor the most recent hitch.
/// A quota cut on either end advances the other end to the same picture.
fn tail(
    header: String,
    rows: impl Iterator<Item = (Key, Result<String, std::collections::TryReserveError>)>,
) -> Result<(String, Option<Key>)> {
    // Write newest first, backwards. A single reversal restores both row
    // order and text without retaining a second copy of the table.
    let mut csv = Vec::new();
    let mut last = None;
    let mut cut = None;
    for (key, line) in rows {
        let line = line?;
        if csv.len() + header.len() + line.len() > PICTURE_BYTES {
            cut = last;
            break;
        }
        csv.try_reserve(line.len())?;
        csv.extend(line.bytes().rev());
        last = Some(key);
    }
    csv.try_reserve(header.len())?;
    csv.extend(header.bytes().rev());
    csv.reverse();
    Ok((String::from_utf8(csv)?, cut))
}

fn push(csv: &mut String, line: String) -> Result<()> {
    csv.try_reserve(line.len())?;
    csv.push_str(&line);
    Ok(())
}

pub fn build(w: &Window, upload: Option<&Upload>, meta: Meta) -> Result<Vec<u8>> {
    let empty = Upload::default();
    let d = upload.unwrap_or(&empty);
    let key = |h: &Host| (h.segment, h.picture);
    let first = w.rows.front().map(|(_, h)| key(h));
    let last = w.rows.back().map(|(_, h)| key(h));
    let device = || {
        d.pictures
            .iter()
            .rev()
            .filter(|r| {
                first.is_some_and(|k| k <= (r.segment, r.picture))
                    && last.is_some_and(|k| k >= (r.segment, r.picture))
            })
            .map(|r| ((r.segment, r.picture), r.try_line()))
    };
    let host = || w.rows.iter().rev().map(|(_, r)| (key(r), r.try_line()));
    let (mut h_csv, h_cut) = tail(Host::header(), host())?;
    let (mut d_csv, d_cut) = tail(Device::header(), device())?;
    let cut = h_cut.max(d_cut);
    if cut > h_cut {
        h_csv = tail(Host::header(), host().take_while(|(k, _)| Some(*k) >= cut))?.0;
    }
    if cut > d_cut {
        d_csv = tail(
            Device::header(),
            device().take_while(|(k, _)| Some(*k) >= cut),
        )?
        .0;
    }
    let host_rows = h_csv.matches('\n').count() - 1;
    let device_rows = d_csv.matches('\n').count() - 1;
    let mut seconds = Second::header();
    for s in w.seconds.iter().chain(&d.seconds) {
        push(&mut seconds, s.try_line()?)?;
    }
    let mut clocks = Clock::header();
    for c in &d.clocks {
        push(&mut clocks, c.try_line()?)?;
    }
    let release = env!("CARGO_PKG_VERSION")
        .split('.')
        .take(3)
        .fold(0u32, |n, v| n * 100 + v.parse::<u32>().unwrap_or(0));
    let os = match std::env::consts::OS {
        "windows" => 1,
        "linux" => 2,
        "macos" => 3,
        _ => 0,
    };
    let manifest = serde_json::to_string(&serde_json::json!({
        "major":MAJOR,"dictionary":1,"release":release,"os":os,"connection":meta.connection,
        "resumed":u8::from(meta.resumed),"elapsed_us":meta.elapsed,"duration_us":meta.elapsed.min(WINDOW_US),
        "stop":meta.stop,"partial":meta.partial,"quota":u8::from(cut.is_some()),
        "host_lost":w.lost+meta.overflow,"device_lost":u64::from(d.lost),
        "device":u8::from(upload.is_some()),"clock":u8::from(!d.clocks.is_empty()),
        "host_rows":host_rows,"device_rows":device_rows
    }))?;
    let mut buffer = Vec::new();
    let capacity = h_csv.len() + d_csv.len() + manifest.len() + seconds.len() + clocks.len() + 1024;
    ensure!(capacity <= ZIP_BYTES);
    #[cfg(test)]
    let capacity = if meta.fail_allocation {
        usize::MAX
    } else {
        capacity
    };
    buffer.try_reserve_exact(capacity)?;
    let mut zip = ZipWriter::new(Cursor::new(buffer));
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default());
    for (name, text) in [
        ("manifest.json", manifest),
        ("host.csv", h_csv),
        ("device.csv", d_csv),
        ("seconds.csv", seconds),
        ("clock.csv", clocks),
    ] {
        if upload.is_none() && matches!(name, "device.csv" | "clock.csv") {
            continue;
        }
        zip.start_file(name, options)?;
        zip.write_all(text.as_bytes())?;
    }
    let bytes = zip.finish()?.into_inner();
    ensure!(bytes.len() <= ZIP_BYTES);
    Ok(bytes)
}

#[test]
fn timing_report_quota_accepts_an_exact_last_line_and_never_part_of_another() {
    let header = String::from("a\n");
    let rows = [
        ((0, 2), "1\n".to_string()),
        ((0, 1), "2".repeat(PICTURE_BYTES - 5) + "\n"),
        ((0, 0), "3\n".into()),
    ];
    let (csv, cut) = tail(header, rows.into_iter().map(|(k, r)| (k, Ok(r)))).unwrap();
    assert_eq!(csv.len(), PICTURE_BYTES);
    assert_eq!(cut, Some((0, 1)));
    assert!(csv.ends_with("\n1\n"));
}
