//! Which surface holds which frame, while several viewers show the newest one, each at its own
//! pace.

use std::time::{Duration, Instant};

/// How many devices can show one app at once.
pub(crate) const VIEWERS: usize = 3;
/// One surface for each viewer, one for the newest frame, and one to fill.
pub(crate) const SURFACES: usize = VIEWERS + 2;

/// What a client that lost frames needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recovery {
    /// A picture that needs no earlier one.
    Whole,
    /// A picture that doesn't refer to these frames.
    Without { first: u32, last: u32 },
}

impl Recovery {
    pub(crate) fn and(self, other: Self) -> Self {
        match (self, other) {
            (
                Self::Without { first, last },
                Self::Without {
                    first: earlier,
                    last: later,
                },
            ) => Self::Without {
                first: first.min(earlier),
                last: last.max(later),
            },
            _ => Self::Whole,
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    slot: usize,
    /// Counts from 1.
    number: u64,
    captured: Instant,
    /// How long the app takes for a frame lately.
    drawn: Duration,
}

/// The longest pause between frames that counts towards `Frame::drawn`, so that the app's pace
/// is found again soon after a still picture.
const LONGEST: Duration = Duration::from_millis(100);

/// How long the app takes for a frame lately, after one that came `gap` after the one before.
pub(crate) fn drawn(before: Duration, gap: Duration) -> Duration {
    let gap = gap.min(LONGEST);
    if before.is_zero() {
        gap
    } else {
        // An eighth of the way, so that one early or late frame doesn't count.
        (before * 7 + gap) / 8
    }
}

/// What a viewer doesn't have yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum News {
    Recovery,
    Frame { captured: Instant, drawn: Duration },
}

#[derive(Default)]
struct Viewer {
    /// The surface its encoder has.
    shown: Option<usize>,
    /// The number of the frame in it, 0 for none.
    number: u64,
    recovery: Option<Recovery>,
}

#[derive(Default)]
pub(crate) struct Frames {
    newest: Option<Frame>,
    filling: Option<usize>,
    viewers: [Option<Viewer>; VIEWERS],
}

impl Frames {
    /// A surface that nobody reads, to fill with the next frame. `None` while one is being filled.
    pub(crate) fn fill(&mut self) -> Option<usize> {
        if self.filling.is_some() {
            return None;
        }
        self.filling = (0..SURFACES).find(|slot| {
            self.newest.is_none_or(|newest| newest.slot != *slot)
                && self
                    .viewers
                    .iter()
                    .flatten()
                    .all(|viewer| viewer.shown != Some(*slot))
        });
        self.filling
    }

    /// Makes the surface from `fill` the newest frame, if it was filled.
    pub(crate) fn filled(&mut self, captured: Option<Instant>) {
        if let (Some(slot), Some(captured)) = (self.filling.take(), captured) {
            self.newest = Some(Frame {
                slot,
                number: self.newest.map_or(0, |newest| newest.number) + 1,
                captured,
                drawn: self.newest.map_or(Duration::ZERO, |newest| {
                    drawn(
                        newest.drawn,
                        captured.saturating_duration_since(newest.captured),
                    )
                }),
            });
        }
    }

    /// Adds a viewer, if there is room, and says which it is.
    pub(crate) fn join(&mut self) -> Option<usize> {
        let place = self.viewers.iter().position(Option::is_none)?;
        *self.viewers.get_mut(place)? = Some(Viewer::default());
        Some(place)
    }

    pub(crate) fn leave(&mut self, place: usize) {
        if let Some(viewer) = self.viewers.get_mut(place) {
            *viewer = None;
        }
    }

    fn viewer(&mut self, place: usize) -> Option<&mut Viewer> {
        self.viewers.get_mut(place)?.as_mut()
    }

    pub(crate) fn recover(&mut self, place: usize, recovery: Recovery) {
        if let Some(viewer) = self.viewer(place) {
            viewer.recovery = Some(match viewer.recovery {
                Some(waiting) => waiting.and(recovery),
                None => recovery,
            });
        }
    }

    /// What `recovery` or `show` has for this viewer.
    pub(crate) fn news(&self, place: usize) -> Option<News> {
        let viewer = self.viewers.get(place)?.as_ref()?;
        if viewer.recovery.is_some() {
            return Some(News::Recovery);
        }
        self.newest
            .filter(|newest| newest.number > viewer.number)
            .map(|newest| News::Frame {
                captured: newest.captured,
                drawn: newest.drawn,
            })
    }

    pub(crate) fn recovery(&mut self, place: usize) -> Option<Recovery> {
        self.viewer(place)?.recovery.take()
    }

    /// The newest frame, if this viewer doesn't have it. The surface it had may be filled again.
    pub(crate) fn show(&mut self, place: usize) -> Option<(usize, Instant)> {
        let newest = self.newest?;
        let viewer = self.viewer(place)?;
        if newest.number <= viewer.number {
            return None;
        }
        // Somebody who just joined gets an older frame that is new to them.
        let captured = if viewer.number == 0 {
            Instant::now()
        } else {
            newest.captured
        };
        viewer.shown = Some(newest.slot);
        viewer.number = newest.number;
        Some((newest.slot, captured))
    }
}
