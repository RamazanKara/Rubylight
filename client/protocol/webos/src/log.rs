//! A small log file in the data folder (`nightjar.log`, the last run plus the one before as
//! `nightjar.log.1`), also written to stderr, which the TV's dev-mode shell shows when the app is
//! started by hand.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Sink {
    file: Option<File>,
    start: Instant,
}

fn sink() -> &'static Mutex<Sink> {
    static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();
    SINK.get_or_init(|| {
        let dir = crate::paths::data_dir();
        let path = dir.join("nightjar.log");
        let _ = fs::rename(&path, dir.join("nightjar.log.1"));
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .ok();
        Mutex::new(Sink {
            file,
            start: Instant::now(),
        })
    })
}

pub fn line(message: &str) {
    let mut sink = sink().lock().unwrap_or_else(|p| p.into_inner());
    let elapsed = sink.start.elapsed();
    let text = format!(
        "[{:>5}.{:03}] {message}\n",
        elapsed.as_secs(),
        elapsed.subsec_millis()
    );
    eprint!("{text}");
    if let Some(file) = sink.file.as_mut() {
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

#[macro_export]
macro_rules! logf {
    ($($arg:tt)*) => {
        $crate::log::line(&format!($($arg)*))
    };
}
