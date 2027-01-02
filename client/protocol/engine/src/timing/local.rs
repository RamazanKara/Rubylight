//! Private one-sided reports for a player without a participating host.
use super::{
    capture::{Collector, Data, Tap},
    *,
};
use rubylight_native_api::timing_report::{Device, PICTURE_BYTES, Second, WINDOW_US, ZIP_BYTES};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const SECONDS_BYTES: usize = 512 << 10;

impl Data {
    pub fn archive(&self, elapsed: i64, stop: u8, partial: u8) -> Option<Vec<u8>> {
        let header = Device::header();
        let mut csv = Vec::new();
        let mut count = 0;
        for r in self.pictures.iter().rev() {
            let line = r.try_line().ok()?;
            if csv.len() + header.len() + line.len() > PICTURE_BYTES {
                break;
            }
            csv.try_reserve(line.len()).ok()?;
            csv.extend(line.bytes().rev());
            count += 1;
        }
        csv.try_reserve(header.len()).ok()?;
        csv.extend(header.bytes().rev());
        csv.reverse();
        let mut seconds = Second::header();
        for r in &self.seconds {
            let line = r.try_line().ok()?;
            if seconds.len() + line.len() > SECONDS_BYTES {
                break;
            }
            seconds.try_reserve(line.len()).ok()?;
            seconds.push_str(&line);
        }
        let elapsed = elapsed.clamp(0, i64::from(u32::MAX));
        let manifest=serde_json::json!({
            "major":MAJOR,"dictionary":1,"device":1,"clock":0,"stop":stop,"partial":partial,
            "elapsed_us":elapsed,"duration_us":elapsed.min(WINDOW_US),"quota":u8::from(count<self.pictures.len()),
            "host_lost":0,"device_lost":self.lost,"device_rows":count,"host_rows":0
        }).to_string();
        let mut buffer = Vec::new();
        let capacity = csv.len() + seconds.len() + manifest.len() + 1024;
        if capacity > ZIP_BYTES {
            return None;
        }
        buffer.try_reserve_exact(capacity).ok()?;
        let mut zip = ZipWriter::new(Cursor::new(buffer));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default());
        for (name, bytes) in [
            ("manifest.json", manifest.as_bytes()),
            ("device.csv", &csv),
            ("seconds.csv", seconds.as_bytes()),
        ] {
            zip.start_file(name, options).ok()?;
            zip.write_all(bytes).ok()?;
        }
        let bytes = zip.finish().ok()?.into_inner();
        (bytes.len() <= ZIP_BYTES).then_some(bytes)
    }
}

fn idle(gone: bool) -> View {
    View {
        phase: Some(Phase::Idle),
        local: true,
        can_start: true,
        gone,
        ..Default::default()
    }
}

pub(super) fn run(
    tap: Arc<Tap>,
    shared: &Arc<Mutex<Ui>>,
    events: &AtomicU8,
    rx: Receiver<Command>,
) {
    let mut collector = None;
    let mut report: Option<Data> = None;
    let mut start = Instant::now();
    let mut stopped = None;
    let mut reason = 1;
    let deadline = Duration::from_secs(1800);
    let mut state = idle(false);
    loop {
        let at = Instant::now();
        let until = stopped.unwrap_or(start) + deadline;
        if stopped.is_some() && at >= until {
            report = None;
            stopped = None;
            state = idle(true);
            let mut ui = shared.lock().unwrap();
            ui.saved = None;
            ui.lease = None;
            events.store(0, Ordering::Release);
        }
        {
            let mut ui = shared.lock().unwrap();
            state.remaining = until.saturating_duration_since(at).as_millis() as u32;
            ui.view = state;
            ui.shown = Some(at);
        }
        let cmd = if state.phase == Some(Phase::Idle) {
            rx.recv().ok()
        } else {
            match rx.recv_timeout(until.saturating_duration_since(at)) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
                Err(mpsc::RecvTimeoutError::Timeout) if collector.is_some() => {
                    Some(Command::Press(Press::Stop))
                }
                Err(_) => continue,
            }
        };
        match cmd {
            None | Some(Command::End) => return,
            Some(Command::Press(Press::Start)) if state.phase == Some(Phase::Idle) => {
                state = idle(false);
                start = Instant::now();
                stopped = None;
                collector = Collector::start(tap.clone(), 0, None);
                if collector.is_some() {
                    state.phase = Some(Phase::Recording);
                    events.store(2, Ordering::Release);
                } else {
                    state.failed = true;
                }
            }
            Some(Command::Press(Press::Stop)) if collector.is_some() => {
                let now = Instant::now();
                stopped = Some(now);
                state.elapsed = now.duration_since(start).min(deadline).as_millis() as u32;
                reason = if state.elapsed >= 1_800_000 { 2 } else { 1 };
                report = collector
                    .take()
                    .and_then(Collector::stop)
                    .map(|w| w.finish(&[], None, crate::session::now_us() as i64));
                state.phase = Some(Phase::Preparing);
            }
            Some(Command::Press(Press::Retry)) if report.is_some() => {
                state.failed = false;
                state.phase = Some(Phase::Preparing);
            }
            Some(Command::Press(Press::Discard)) => {
                collector = None;
                stopped = None;
                report = None;
                state = idle(false);
                let mut ui = shared.lock().unwrap();
                ui.saved = None;
                ui.lease = None;
                ui.discarding = false;
                events.store(0, Ordering::Release);
            }
            Some(Command::Save(dir)) if report.is_some() => {
                let bytes = report
                    .as_ref()
                    .and_then(|d| d.archive(i64::from(state.elapsed) * 1000, reason, 6));
                store_file(dir, bytes, shared, events, false);
                state.failed = shared.lock().unwrap().view.failed;
            }
            _ => {}
        }
        if state.phase == Some(Phase::Preparing) {
            shared.lock().unwrap().view = state;
            let file = report
                .as_ref()
                .and_then(|d| d.archive(i64::from(state.elapsed) * 1000, reason, 6));
            state.bytes = file.as_ref().map_or(0, |f| f.len() as u32);
            state.phase = Some(if file.is_some() {
                Phase::Ready
            } else {
                Phase::Failed
            });
        }
    }
}
