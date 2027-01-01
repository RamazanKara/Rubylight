//! What the watcher has to know of a program: whether its text may be read, whether it is a
//! browser, and how many watchers had it describe its pages.
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Terminals: what one shows is a text area like any other, and its output (keys, a printed
/// `.env`) must never become the text around the cursor. Linux has the same rule.
const TERMINALS: [&str; 8] = [
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "org.alacritty",
    "io.alacritty",
    "dev.warp",
];

/// Whether the text of the program with this bundle id may be read: never a terminal's, nor that
/// of a program that cannot be told from one. Previews have a longer id (`dev.warp.Warp-Preview`).
pub(super) fn readable(bundle: Option<&str>) -> bool {
    bundle.is_some_and(|bundle| {
        !TERMINALS.iter().any(|terminal| {
            bundle
                .get(..terminal.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(terminal))
                && matches!(
                    bundle.as_bytes().get(terminal.len()),
                    None | Some(b'.' | b'-')
                )
        })
    })
}

/// The application (`Chrome.app`) that `program` is in.
pub(super) fn application(program: &Path) -> Option<PathBuf> {
    program
        .ancestors()
        .find(|folder| folder.extension().is_some_and(|kind| kind == "app"))
        .map(Path::to_owned)
}

/// Whether the application is a Chromium browser or made with Electron: both keep these pictures
/// in a framework. So do games and launchers that only embed a browser, which are left alone.
pub(super) fn chromium(application: &Path) -> bool {
    std::fs::read_dir(application.join("Contents/Frameworks")).is_ok_and(|frameworks| {
        frameworks.flatten().any(|framework| {
            framework.file_name() != "Chromium Embedded Framework.framework"
                && framework
                    .path()
                    .join("Resources/chrome_100_percent.pak")
                    .exists()
        })
    })
}

/// Whether the bundle id is Firefox's, in any of its editions. It describes its pages for the same
/// request as Chromium.
pub(super) fn firefox(bundle: &str) -> bool {
    bundle.starts_with("org.mozilla.firefox") || bundle == "org.mozilla.nightly"
}

/// A program is asked again after this long. Chrome waits two seconds after each request.
const AGAIN: Duration = Duration::from_secs(5);

/// One program while it runs: a process id is given again, and a process may start another
/// program in its own place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Process {
    pub(super) pid: i32,
    pub(super) unique: u64,
    /// The kernel's version of the process id, new with each program.
    pub(super) version: u32,
}

/// The programs asked to describe their pages. All watchers share one: a program has a single
/// switch, and off is off for everybody. A program may take its time to answer, so none is called
/// under the lock. One asked just as the last watcher before leaves it is asked again after
/// [`AGAIN`].
pub(super) struct Asked(Mutex<Vec<Program>>);

struct Program {
    process: Process,
    watchers: usize,
    at: Instant,
    /// Switched on here, not by somebody else such as a screen reader.
    ours: bool,
}

impl Asked {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn programs(&self) -> MutexGuard<'_, Vec<Program>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A watcher found no focus in `process`; `joins` the first time. Asked again after
    /// [`AGAIN`], as a screen reader that stops takes the pages from everybody.
    pub(super) fn ask(
        &self,
        process: Process,
        joins: bool,
        now: Instant,
        is_on: impl FnOnce() -> bool,
        switch_on: impl FnOnce(),
    ) {
        if !self.is_due(process, joins, now) {
            return;
        }
        let on = is_on();
        // Noted before the switch: this watcher has joined, so nobody takes it back meanwhile.
        if self.is_ours(process, !on) {
            switch_on();
        }
    }

    fn is_due(&self, process: Process, joins: bool, now: Instant) -> bool {
        let mut programs = self.programs();
        let Some(program) = programs.iter_mut().find(|it| it.process == process) else {
            programs.push(Program {
                process,
                watchers: 1,
                at: now,
                ours: false,
            });
            return true;
        };
        program.watchers += usize::from(joins);
        let due = now.saturating_duration_since(program.at) >= AGAIN;
        if due {
            program.at = now;
        }
        due
    }

    /// Whether the switch is this host's, from now on if it is `off`.
    fn is_ours(&self, process: Process, off: bool) -> bool {
        let mut programs = self.programs();
        let program = programs.iter_mut().find(|it| it.process == process);
        program.is_some_and(|program| {
            program.ours |= off;
            program.ours
        })
    }

    /// A watcher that joined ends. Only the last one takes back what was switched on here, and
    /// only from the program it was: `running` says which one has the process id by now.
    pub(super) fn leave(
        &self,
        process: Process,
        running: impl FnOnce(i32) -> Option<Process>,
        switch_off: impl FnOnce(),
    ) {
        if self.was_last(process) && running(process.pid) == Some(process) {
            switch_off();
        }
    }

    /// Whether the last watcher left a program that was switched on here.
    fn was_last(&self, process: Process) -> bool {
        let mut programs = self.programs();
        let Some(index) = programs.iter().position(|it| it.process == process) else {
            return false;
        };
        programs[index].watchers -= 1;
        programs[index].watchers == 0 && programs.swap_remove(index).ours
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_terminal_is_never_read_and_neither_is_an_unknown_program() {
        for terminal in TERMINALS {
            assert!(!readable(Some(terminal)), "{terminal}");
        }
        for terminal in ["dev.warp.Warp-Stable", "com.mitchellh.ghostty.debug"] {
            assert!(!readable(Some(terminal)), "{terminal}");
        }
        assert!(!readable(None));
        for other in ["com.apple.Notes", "com.apple.TerminalNotes", "dev", ""] {
            assert!(readable(Some(other)), "{other}");
        }
    }

    #[test]
    fn only_browsers_and_electron_programs_are_asked_for_pages() {
        let root = tempfile::tempdir().unwrap();
        for (name, framework, asked) in [
            ("Chrome", Some("Google Chrome Framework.framework"), true),
            ("Editor", Some("Electron Framework.framework"), true),
            (
                "Launcher",
                Some("Chromium Embedded Framework.framework"),
                false,
            ),
            ("Game", None, false),
        ] {
            let app = root.path().join(format!("{name}.app"));
            let frameworks = app.join("Contents/Frameworks");
            std::fs::create_dir_all(frameworks.join("Other.framework/Resources")).unwrap();
            if let Some(framework) = framework {
                let resources = frameworks.join(framework).join("Resources");
                std::fs::create_dir_all(&resources).unwrap();
                std::fs::write(resources.join("chrome_100_percent.pak"), "").unwrap();
            }
            let program = app.join("Contents/MacOS").join(name);
            assert_eq!(application(&program).as_deref(), Some(app.as_path()));
            assert_eq!(chromium(&app), asked, "{name}");
        }
        for edition in ["firefox", "firefoxdeveloperedition", "nightly"] {
            assert!(firefox(&format!("org.mozilla.{edition}")), "{edition}");
        }
        assert!(!firefox("org.mozilla.thunderbird") && !firefox("com.apple.Safari"));
        assert_eq!(application(Path::new("/usr/bin/true")), None);
    }

    const ONE: Process = Process {
        pid: 1,
        unique: 7,
        version: 3,
    };

    #[test]
    fn only_the_last_watcher_takes_the_pages_back() {
        let (on, now) = (Cell::new(false), Instant::now());
        let asked = Asked::new();
        asked.ask(ONE, true, now, || on.get(), || on.set(true));
        asked.ask(ONE, true, now, || on.get(), || on.set(true));
        asked.leave(ONE, |_| Some(ONE), || on.set(false));
        assert!(on.get());
        asked.leave(ONE, |_| Some(ONE), || on.set(false));
        assert!(!on.get());
    }

    #[test]
    fn a_program_that_tells_of_no_focus_again_is_asked_again_after_a_pause() {
        let (times, now) = (Cell::new(0), Instant::now());
        let asked = Asked::new();
        let ask = |joins, now| {
            asked.ask(ONE, joins, now, || false, || times.set(times.get() + 1));
        };
        ask(true, now);
        ask(false, now + AGAIN / 2);
        assert_eq!(times.get(), 1);
        ask(false, now + AGAIN);
        assert_eq!(times.get(), 2);
    }

    #[test]
    fn what_a_screen_reader_switched_on_stays_on() {
        let asked = Asked::new();
        let now = Instant::now();
        asked.ask(ONE, true, now, || true, || panic!("it was on"));
        asked.leave(ONE, |_| Some(ONE), || panic!("it is not ours"));
    }

    #[test]
    fn another_program_with_the_same_process_id_is_left_alone() {
        let now = Instant::now();
        for other in [
            Process { unique: 8, ..ONE },
            // It started another program in its place.
            Process { version: 4, ..ONE },
        ] {
            let asked = Asked::new();
            asked.ask(ONE, true, now, || false, || ());
            let looked = Cell::new(false);
            let on = || {
                looked.set(true);
                true
            };
            asked.ask(other, true, now, on, || panic!("a screen reader's"));
            assert!(looked.get(), "asked for itself");
            asked.leave(ONE, |_| Some(other), || panic!("another program"));
            asked.leave(other, |_| Some(other), || panic!("a screen reader's"));
        }
        let asked = Asked::new();
        asked.ask(ONE, true, now, || false, || ());
        asked.leave(ONE, |_| None, || panic!("it ended"));
    }

    #[test]
    fn no_program_is_called_while_others_wait() {
        let asked = Asked::new();
        let called = Cell::new(0);
        let free = || {
            called.set(called.get() + 1);
            assert!(asked.0.try_lock().is_ok());
        };
        let is_on = || {
            free();
            false
        };
        asked.ask(ONE, true, Instant::now(), is_on, free);
        let running = |_| {
            free();
            Some(ONE)
        };
        asked.leave(ONE, running, free);
        assert_eq!(called.get(), 4);
    }
}
