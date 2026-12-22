//! The graphics card check a person starts under Help: tries a few made-up streams on the real
//! driver ([`butterpollo_media_policy::graphics_check`]) and keeps a report for them to read.
//! Nothing starts it by itself, nothing sends the report, and it is gone with the host. It makes
//! way for a stream at once.

use super::{Host, Shared, codec_probe::STANDARD_CODECS};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    codec_support::Codec,
    graphics_check::{Case, Outcome, Report, cases, reported_setting},
};
use butterpollo_win_graphics::codec_probe::Interrupted;
use serde::Serialize;
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
};

/// Tries one stream in a child process: `codec_probe::check_with`, or a fake in tests.
pub type Try = fn(&Config, Case, &dyn Fn() -> bool) -> Result<Outcome>;

/// What the console shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    /// The stream being tried.
    pub now: Option<String>,
    /// The finished report, word for word what is copied or saved.
    pub report: Option<String>,
}

#[derive(Default)]
pub struct Check {
    progress: Mutex<Progress>,
    stop: AtomicBool,
}

impl Check {
    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn progress(&self) -> Progress {
        self.lock().clone()
    }

    /// The person ends the check; what was measured so far is reported.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// The person is done with the report.
    pub fn forget(&self) {
        let mut progress = self.lock();
        if !progress.running {
            *progress = Progress::default();
        }
    }
}

impl Host {
    /// Starts the check on a thread of its own. The error says why it cannot run now.
    pub fn start_graphics_check(self: &Arc<Self>, attempt: Try) -> Result<(), &'static str> {
        if self.launching_or_streaming() {
            return Err("A stream is running. End it first, then start the check.");
        }
        if self.probing_codecs.load(Ordering::Acquire) {
            return Err(
                "Rubylight is still looking for this PC's encoders. Try again in a minute.",
            );
        }
        let cases = cases(self.codecs.load(Ordering::Acquire) & STANDARD_AND_444);
        if cases.is_empty() {
            return Err(
                "Rubylight found no video encoder on this PC, so there is nothing to check.",
            );
        }
        {
            let mut progress = self.graphics_check.lock();
            if progress.running {
                return Err("The check is already running.");
            }
            *progress = Progress {
                running: true,
                total: cases.len(),
                ..Default::default()
            };
        }
        self.graphics_check.stop.store(false, Ordering::Release);
        let host = self.clone();
        let started = std::thread::Builder::new()
            .name("graphics-check".into())
            .spawn(move || {
                let end = Ended(host);
                let text = end.0.run_graphics_check(&cases, attempt);
                end.0.graphics_check.lock().report = Some(text);
            });
        if started.is_err() {
            *self.graphics_check.lock() = Progress::default();
            return Err("Windows could not start the check. Try again.");
        }
        Ok(())
    }

    fn run_graphics_check(self: &Arc<Self>, cases: &[Case], attempt: Try) -> String {
        let config = self
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut report = self.graphics_facts(&config);
        // Not beside another optional probe, which would spoil both.
        let _alone = match self.optional_probe.try_lock() {
            Ok(alone) => alone,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                report.left_out = cases.len();
                report.ended_early =
                    Some("Rubylight was checking this PC's encoders. Start it again.".into());
                return self.clean_report(&report);
            }
        };
        let asked = || self.graphics_check.stop.load(Ordering::Acquire);
        let stop = || asked() || self.stop.load(Ordering::Acquire) || self.launching_or_streaming();
        for (done, case) in cases.iter().enumerate() {
            {
                let mut progress = self.graphics_check.lock();
                progress.done = done;
                progress.now = Some(case.label());
            }
            let ended = if stop() {
                Err(Interrupted.into())
            } else {
                attempt(&config, *case, &stop)
            };
            let why = match ended {
                Ok(outcome) => {
                    let (goes_on, why) = (outcome.goes_on(), outcome.why_it_ends());
                    report.tries.push((*case, outcome));
                    if goes_on {
                        continue;
                    }
                    why.to_owned()
                }
                Err(error) if error.is::<Interrupted>() && asked() => "You stopped it.".to_owned(),
                Err(error) if error.is::<Interrupted>() => {
                    "It made way for a stream. Start it again when no stream runs.".to_owned()
                }
                Err(error) => format!("{error:#}"),
            };
            report.left_out = cases.len() - report.tries.len();
            report.ended_early = Some(why);
            break;
        }
        self.clean_report(&report)
    }

    fn graphics_facts(&self, config: &Config) -> Report {
        use butterpollo_win_graphics::{capture, host_diag};
        let system = host_diag::cached();
        let codecs = self.codecs.load(Ordering::Acquire);
        let cards = capture::ComGuard::new()
            .and_then(|_com| capture::gpus())
            .map(|gpus| gpus.into_iter().map(|gpu| gpu.name).collect())
            .unwrap_or_default();
        Report {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            windows: system.os.clone(),
            cards,
            driver: system.gpu_driver.clone(),
            scheduling: host_diag::hardware_scheduling(),
            settings: config
                .values
                .iter()
                .filter(|(key, _)| reported_setting(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            missing: Codec::ALL
                .into_iter()
                .filter(|codec| codecs & codec.bit() == 0)
                .map(Codec::label)
                .collect(),
            ..Default::default()
        }
    }

    /// The report without any name, address, path or number that stands for a person or a
    /// device. A driver's error or a warning is free text, so every value goes through the filter.
    fn clean_report(self: &Arc<Self>, report: &Report) -> String {
        let names = crate::assist::names(self);
        report.text(&|text| names.line(text))
    }
}

/// The modes the check knows, of the bits the probe publishes.
const STANDARD_AND_444: u32 = STANDARD_CODECS | 0x7c_0000;

/// Ends the check whatever happened to its thread.
struct Ended(Shared);

impl Drop for Ended {
    fn drop(&mut self) {
        let mut progress = self.0.graphics_check.lock();
        progress.running = false;
        progress.now = None;
        progress.done = progress.total;
    }
}

#[cfg(test)]
mod tests;
