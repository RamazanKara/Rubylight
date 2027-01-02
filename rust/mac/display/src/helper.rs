//! Short-lived copies of the host that change displays in its place.
//!
//! macOS shows a process that completed a display change only snapshots of the display list from
//! then on. The host has to see its virtual displays come and go, so it never changes one itself.

use anyhow::{Context, Result, ensure};
use objc2_core_graphics::{
    CGBeginDisplayConfiguration, CGCancelDisplayConfiguration, CGCompleteDisplayConfiguration,
    CGConfigureOption, CGDisplayConfigRef, CGError,
};
use std::{
    io::Read,
    os::fd::AsRawFd,
    process::{Child, Command, Stdio},
    ptr,
    time::{Duration, Instant},
};

/// How long a killed helper holds up the display owner before another thread waits for it.
const END_BUDGET: Duration = Duration::from_millis(500);
const DONE: &str = "done";

/// The helper's side: tells the host how the change went.
#[allow(clippy::print_stdout)]
pub(crate) fn answer(done: Result<()>) -> Result<()> {
    match &done {
        Ok(()) => println!("{DONE}"),
        Err(error) => println!("{error:#}"),
    }
    done
}

/// Report time spent changing the layout separately from process startup.
#[allow(clippy::print_stdout)]
pub(crate) fn answer_layout(done: Result<Duration>) -> Result<()> {
    match done {
        Ok(elapsed) => {
            println!("{DONE} {}", elapsed.as_millis());
            Ok(())
        }
        Err(error) => answer(Err(error)),
    }
}

/// The helper's side: waits until the host closes this process's standard input, and looks every
/// `often` meanwhile.
pub(crate) fn until_the_host_ends(often: Option<Duration>, mut look: impl FnMut()) {
    let often = often.map_or(-1, |often| often.as_millis() as i32);
    let mut input = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `input` is one live pollfd.
        match unsafe { libc::poll(&mut input, 1, often) } {
            0 => look(),
            -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
            _ => return,
        }
    }
}

/// Makes the changes `set` asks for in one transaction, for as long as `option` says. Only in a
/// helper process.
pub(crate) fn configure(
    option: CGConfigureOption,
    set: impl FnOnce(CGDisplayConfigRef) -> CGError,
) -> Result<()> {
    let mut transaction: CGDisplayConfigRef = ptr::null_mut();
    // SAFETY: A writable out pointer is provided. CoreGraphics owns the transaction until
    // it is passed to Complete or Cancel exactly once.
    let begin = unsafe { CGBeginDisplayConfiguration(&mut transaction) };
    ensure!(
        begin == CGError::Success && !transaction.is_null(),
        "macOS could not start the display configuration ({})",
        begin.0
    );
    let set = set(transaction);
    if set != CGError::Success {
        // SAFETY: The pending transaction has not yet been completed or cancelled.
        unsafe { CGCancelDisplayConfiguration(transaction) };
        anyhow::bail!("macOS refused the display change ({})", set.0);
    }
    // SAFETY: This is the live transaction. Complete consumes it even when the request fails.
    let completed = unsafe { CGCompleteDisplayConfiguration(transaction, option) };
    ensure!(
        completed == CGError::Success,
        "macOS could not change the displays ({})",
        completed.0
    );
    Ok(())
}

/// A helper that did its work. Dropping it ends it.
pub(crate) struct Helper(Option<Child>, pub(crate) Timings);

#[derive(Default, Clone, Copy)]
pub(crate) struct Timings {
    pub(crate) spawn_ms: u128,
    pub(crate) ready_ms: u128,
    pub(crate) layout_ms: u128,
}

impl Helper {
    /// Runs this program with `flag` and its `numbers` until it says that it is done.
    pub fn of_host(flag: &str, numbers: &[u32], until: Instant) -> Result<Self> {
        let host = std::env::current_exe()?;
        // A test is no host: the live display tests name a built one.
        #[cfg(test)]
        let host = std::env::var_os("RUBYLIGHT_TEST_HOST").map_or(host, Into::into);
        let mut command = Command::new(host);
        command
            .arg(flag)
            .args(numbers.iter().map(ToString::to_string));
        Self::start(&mut command, until)
    }

    fn start(command: &mut Command, until: Instant) -> Result<Self> {
        let began = Instant::now();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("could not start the display helper")?;
        let spawn_ms = began.elapsed().as_millis();
        let answers = child.stdout.take();
        // Ends the helper when the rest fails.
        let mut helper = Self(Some(child), Timings::default());
        let mut answers = answers.context("the display helper has no output")?;
        let mut wait = libc::pollfd {
            fd: answers.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let left = until.saturating_duration_since(Instant::now()).as_millis() as i32;
        // SAFETY: `wait` is one live pollfd and its descriptor is open through the call.
        let ready = unsafe { libc::poll(&mut wait, 1, left) };
        ensure!(ready > 0, "the display helper did not answer in time");
        let mut answer = [0; 256];
        let length = answers.read(&mut answer)?;
        let answer = String::from_utf8_lossy(&answer[..length]);
        let answer = answer.trim();
        let layout = answer.strip_prefix("done ").and_then(|ms| ms.parse().ok());
        ensure!(
            answer == DONE || layout.is_some(),
            "the display helper could not do it: {answer}"
        );
        helper.1 = Timings {
            spawn_ms,
            ready_ms: began.elapsed().as_millis(),
            layout_ms: layout.unwrap_or_default(),
        };
        Ok(helper)
    }

    /// Only a particular successful wait result can signal a deliberate dismissal.
    pub(crate) fn exited_with(&mut self, code: i32) -> bool {
        self.0
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
            .and_then(|status| status.code())
            == Some(code)
    }

    /// Whether it ended by itself.
    pub fn ended(&mut self) -> bool {
        self.0
            .as_mut()
            .is_none_or(|child| !matches!(child.try_wait(), Ok(None)))
    }

    #[cfg(test)]
    pub(crate) fn pid(&self) -> Option<i32> {
        self.0.as_ref().map(|child| child.id() as i32)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        let until = Instant::now() + END_BUDGET;
        while let Ok(None) = child.try_wait() {
            if Instant::now() >= until {
                tracing::warn!("the display helper has not ended yet");
                std::thread::spawn(move || child.wait());
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
pub(crate) fn script(script: &str, budget: Duration) -> Result<Helper> {
    let mut command = Command::new("/bin/sh");
    Helper::start(command.args(["-c", script]), Instant::now() + budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLENTY: Duration = Duration::from_secs(10);

    #[test]
    fn layout_time_is_reported_separately_from_startup() {
        let held = script("echo done 517; exec cat", PLENTY).unwrap();
        assert_eq!(held.1.layout_ms, 517);
        assert!(held.1.ready_ms >= held.1.spawn_ms);
        assert!(script("echo done invalid", PLENTY).is_err());
    }

    #[test]
    fn a_helper_lives_until_it_is_dropped() {
        let mut held = script("echo done; exec cat", PLENTY).unwrap();
        assert!(!held.ended());
        let pid = held.0.as_ref().unwrap().id() as i32;
        drop(held);
        // SAFETY: signal 0 only asks whether the process is there.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }

    /// The test runs itself as the helper: standard input is the whole process's.
    #[test]
    fn a_helper_looks_again_and_again_until_the_host_ends() {
        const CHILD: &str = "RUBYLIGHT_TEST_LOOKS";
        if std::env::var_os(CHILD).is_some() {
            let mut looks = 0;
            until_the_host_ends(Some(Duration::from_millis(10)), || looks += 1);
            assert!(looks > 1, "{looks}");
            return;
        }
        let name = std::thread::current().name().unwrap().to_owned();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([&name, "--exact"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none());
        // As when the host dies.
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn a_helper_that_ends_by_itself_is_noticed() {
        let mut held = script("echo done", PLENTY).unwrap();
        let until = Instant::now() + PLENTY;
        while !held.ended() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_helper_that_refuses_ends_or_hangs_is_an_error_in_time() {
        let error = |text, budget| script(text, budget).err().unwrap().to_string();
        assert!(error("echo the display is not on; exec cat", PLENTY).contains("is not on"));
        assert!(error("exit 1", PLENTY).contains("could not do it"));
        let began = Instant::now();
        assert!(error("exec sleep 60", Duration::from_millis(100)).contains("in time"));
        assert!(began.elapsed() < PLENTY);
    }
}
