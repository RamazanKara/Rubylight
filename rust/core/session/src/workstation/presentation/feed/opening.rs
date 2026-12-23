//! How far one window's picture got, and when. A failed start then says in
//! the host's log which step it was at. Times and step names only.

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
    /// Send the finished picture.
    Deliver,
    /// Ask the worker for the game's sound.
    Sound,
}

impl Step {
    const ALL: [Self; 7] = [
        Self::Look,
        Self::Isolation,
        Self::Refresh,
        Self::Encode,
        Self::Poll,
        Self::Deliver,
        Self::Sound,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Isolation => "isolation",
            Self::Refresh => "refresh",
            Self::Encode => "encode",
            Self::Poll => "poll",
            Self::Deliver => "deliver",
            Self::Sound => "sound",
        }
    }
}

pub(in crate::workstation) struct Opening {
    since: Instant,
    /// Started last, and whether it is still running.
    last: Option<(Step, Instant, bool)>,
    /// When each step first succeeded, and how long that took.
    first: [Option<(Duration, Duration)>; Step::ALL.len()],
}

impl Opening {
    pub(super) fn new(since: Instant) -> Self {
        Self {
            since,
            last: None,
            first: Default::default(),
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
        let first = &mut self.first[*step as usize];
        if first.is_some() {
            return false;
        }
        let now = Instant::now();
        *first = Some((
            now.saturating_duration_since(self.since),
            now.saturating_duration_since(*began),
        ));
        true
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
}
