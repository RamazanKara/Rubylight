//! The log, written to the standard error and kept for a while for the admin page.

use crate::lock;
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::Mutex,
};

/// How many lines are kept.
const LINES: usize = 200;

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Takes one event with each write.
struct Both;

impl Write for Both {
    fn write(&mut self, event: &[u8]) -> io::Result<usize> {
        let mut recent = lock(&RECENT);
        recent.extend(String::from_utf8_lossy(event).lines().map(str::to_owned));
        let extra = recent.len().saturating_sub(LINES);
        recent.drain(..extra);
        drop(recent);
        io::stderr().write_all(event)?;
        Ok(event.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

pub(crate) fn start() {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .with_ansi(false)
        .with_writer(|| Both)
        .init();
}

/// The last lines, oldest first.
pub(crate) fn recent() -> Vec<String> {
    lock(&RECENT).iter().cloned().collect()
}
