//! How far one window's picture got, and when. A failed start then says in
//! the host's log which step it was at. While it runs, a line every ten
//! seconds says how often each step ran and which share of the time it took.
//! Times and step names only.

use std::{
    fmt,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::workstation) enum Step {
    /// Ask the worker for a captured picture.
    Look,
    /// Have the host prove the session's isolation again.
    Isolation,
    /// Start a new capture of a window that supplied no picture.
    Refresh,
    /// Hand one captured picture to the encoder.
    Encode,
    /// Ask the encoder for that picture.
    Poll,
    /// A finished picture lies there until its connection takes it.
    Handover,
    /// Send the finished picture, with every check that needs.
    Deliver,
    /// Of that, asking the worker for its own checks of the window.
    WindowCheck,
    /// Ask the worker for the game's sound.
    Sound,
    /// Ask the worker for its checks once more before that sound leaves.
    SoundCheck,
}

impl Step {
    const ALL: [Self; 10] = [
        Self::Look,
        Self::Isolation,
        Self::Refresh,
        Self::Encode,
        Self::Poll,
        Self::Handover,
        Self::Deliver,
        Self::WindowCheck,
        Self::Sound,
        Self::SoundCheck,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Isolation => "isolation",
            Self::Refresh => "refresh",
            Self::Encode => "encode",
            Self::Poll => "poll",
            Self::Handover => "handover",
            Self::Deliver => "deliver",
            Self::WindowCheck => "window check",
            Self::Sound => "sound",
            Self::SoundCheck => "sound check",
        }
    }
}

/// How long one line about the running steps covers.
const SPAN: Duration = Duration::from_secs(10);

/// What the steps cost since the last line.
struct Spent {
    since: Instant,
    steps: [(u32, Duration, Duration); Step::ALL.len()],
    pictures: u32,
    sounds: u32,
    /// Looks that found no new picture.
    empty: u32,
}

impl Spent {
    fn new(since: Instant) -> Self {
        Self {
            since,
            steps: Default::default(),
            pictures: 0,
            sounds: 0,
            empty: 0,
        }
    }

    fn add(&mut self, step: Step, took: Duration) {
        let (count, sum, longest) = &mut self.steps[step as usize];
        *count += 1;
        *sum += took;
        *longest = took.max(*longest);
    }
}

/// `59.8 pictures/s, 200.1 sound packets/s; look 120x 31% (2.6 ms, longest 9.0 ms)`
impl fmt::Display for Spent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let span = self.since.elapsed().as_secs_f64().max(0.001);
        write!(
            f,
            "{:.1} pictures/s, {:.1} sound packets/s",
            f64::from(self.pictures) / span,
            f64::from(self.sounds) / span
        )?;
        let mut separator = "; ";
        for step in Step::ALL {
            let (count, sum, longest) = self.steps[step as usize];
            if count != 0 {
                write!(
                    f,
                    "{separator}{} {count}x {:.0}% ({:.1} ms, longest {:.1} ms)",
                    step.name(),
                    sum.as_secs_f64() * 100.0 / span,
                    sum.as_secs_f64() * 1000.0 / f64::from(count),
                    longest.as_secs_f64() * 1000.0
                )?;
                separator = ", ";
            }
        }
        if self.empty != 0 {
            write!(f, "; {} looks found nothing new", self.empty)?;
        }
        Ok(())
    }
}

pub(in crate::workstation) struct Opening {
    since: Instant,
    /// Started last, and whether it is still running.
    last: Option<(Step, Instant, bool)>,
    /// When each step first succeeded, and how long that took.
    first: [Option<(Duration, Duration)>; Step::ALL.len()],
    spent: Spent,
}

impl Opening {
    pub(super) fn new(since: Instant) -> Self {
        Self {
            since,
            last: None,
            first: Default::default(),
            spent: Spent::new(since),
        }
    }

    pub(in crate::workstation) fn begin(&mut self, step: Step) {
        self.last = Some((step, Instant::now(), true));
    }

    /// The step begun last succeeded. True the first time.
    pub(in crate::workstation) fn done(&mut self) -> bool {
        let Some((step, began, running)) = &mut self.last else {
            return false;
        };
        *running = false;
        let now = Instant::now();
        self.spent.add(*step, now.saturating_duration_since(*began));
        let first = &mut self.first[*step as usize];
        if first.is_some() {
            return false;
        }
        *first = Some((
            now.saturating_duration_since(self.since),
            now.saturating_duration_since(*began),
        ));
        true
    }

    /// A step that somebody else timed, or that is a part of another one.
    pub(super) fn took(&mut self, step: Step, time: Duration) {
        self.spent.add(step, time);
    }

    pub(super) fn nothing_new(&mut self) {
        self.spent.empty += 1;
    }

    /// One picture or one packet of sound went to the device.
    pub(in crate::workstation) fn sent(&mut self, step: Step) {
        match step {
            Step::Sound => self.spent.sounds += 1,
            _ => self.spent.pictures += 1,
        }
    }

    /// What the last ten seconds cost, once they are over.
    pub(in crate::workstation) fn spent(&mut self, now: Instant) -> Option<String> {
        if now.saturating_duration_since(self.spent.since) < SPAN {
            return None;
        }
        let line = self.spent.to_string();
        self.spent = Spent::new(now);
        Some(line)
    }

    /// Run one step. An error leaves it as the one that was running.
    pub(super) fn run<T, E>(
        &mut self,
        step: Step,
        work: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.begin(step);
        let result = work()?;
        self.done();
        Ok(result)
    }
}

/// `at 640 ms in refresh for 12 ms; first look 3 ms (2 ms), isolation 512 ms (9 ms)`
impl fmt::Display for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at {} ms", self.since.elapsed().as_millis())?;
        if let Some((step, began, running)) = self.last {
            let relation = if running { "in" } else { "after" };
            write!(
                f,
                " {relation} {} for {} ms",
                step.name(),
                began.elapsed().as_millis()
            )?;
        }
        let mut separator = "; first ";
        for step in Step::ALL {
            if let Some((at, took)) = self.first[step as usize] {
                write!(
                    f,
                    "{separator}{} {} ms ({} ms)",
                    step.name(),
                    at.as_millis(),
                    took.as_millis()
                )?;
                separator = ", ";
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_step_is_named_beside_those_that_worked() {
        let mut opening = Opening::new(Instant::now());
        assert!(opening.run(Step::Look, || Ok::<_, ()>(())).is_ok());
        assert!(opening.run(Step::Refresh, || Err::<(), _>(())).is_err());
        let text = opening.to_string();
        assert!(text.contains(" in refresh for "), "{text}");
        assert!(text.contains("; first look "), "{text}");
        assert!(!text.contains(", refresh"), "{text}");
        // Only the first success counts, so the line stays about the start.
        opening.begin(Step::Look);
        assert!(!opening.done());
        assert!(opening.to_string().contains(" after look for "));
    }

    #[test]
    fn ten_seconds_make_one_line_with_the_rates_and_the_share_of_each_step() {
        let start = Instant::now().checked_sub(SPAN).unwrap();
        let mut opening = Opening::new(start);
        assert!(opening.spent(start + SPAN / 2).is_none());
        for _ in 0..600 {
            opening.spent.add(Step::Look, Duration::from_millis(5));
            opening.sent(Step::Deliver);
        }
        opening.spent.add(Step::Sound, Duration::from_millis(500));
        opening.sent(Step::Sound);
        opening.nothing_new();
        opening.took(Step::Deliver, Duration::from_millis(9));
        opening.took(Step::WindowCheck, Duration::from_millis(3));
        let line = opening.spent(Instant::now()).unwrap();
        assert!(
            line.contains(" pictures/s, 0.1 sound packets/s; "),
            "{line}"
        );
        assert!(line.contains("look 600x "), "{line}");
        assert!(
            line.contains("% (3.0 ms, longest 3.0 ms), sound 1x "),
            "{line}"
        );
        assert!(line.contains(" ms), deliver 1x "), "{line}");
        assert!(line.ends_with("; 1 looks found nothing new"), "{line}");
        // The next line starts from nothing.
        assert!(opening.spent(Instant::now()).is_none());
        assert!(!opening.spent.to_string().contains("look"));
    }
}
