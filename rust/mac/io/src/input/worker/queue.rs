//! Per-peer desktop input mailbox for macOS. Never holds the queue mutex while
//! posting `CGEvent`s or waiting for global key/button ordering.

use super::*;
use butterpollo_input_policy::input::Batch;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

// After a quarter second without service, drop stale presses instead of
// replaying old clicks.
const MAX_AGE: Duration = Duration::from_millis(250);
const MAX_EVENTS: usize = 1024;
const MAX_COMMANDS: usize = 256;
// Chunk large pastes so another peer or a handoff never waits behind thousands
// of characters at once.
const PART: usize = 16;

#[derive(Default)]
pub(super) struct Dropped {
    pub events: usize,
    pub characters: usize,
}

impl Dropped {
    fn record(&mut self, event: &Event) {
        self.events += 1;
        if let Event::Text(text) = event {
            self.characters += text.chars().count();
        }
    }
}

/// Distinguishes steady progress on a long paste from a stalled OS post.
#[derive(Default)]
pub(super) struct Progress {
    last: Option<Instant>,
    stalled_until: Option<Instant>,
}

impl Progress {
    pub fn opened() -> Self {
        Self {
            last: Some(Instant::now()),
            stalled_until: None,
        }
    }

    pub fn finished(&mut self, started: Instant, now: Instant) {
        if now.saturating_duration_since(started) >= MAX_AGE {
            self.stalled_until = Some(now);
        }
        self.last = Some(now);
    }

    pub fn current(&self, queued: Instant, now: Instant) -> bool {
        self.stalled_until.is_none_or(|until| queued >= until)
            && now.saturating_duration_since(self.last.map_or(queued, |last| last.max(queued)))
                < MAX_AGE
    }
}

pub(super) struct Input {
    pub events: Vec<Event>,
    pub received: Option<Instant>,
    pub queued: Instant,
}

impl Input {
    /// Keep motion on both sides of each release so a drag releases at the
    /// intended position even after a stall.
    pub fn retain_releases(&mut self) -> Dropped {
        let mut dropped = Dropped::default();
        self.events.retain(|event| {
            let keep = match event {
                Event::Keyboard { down, .. } | Event::MouseButton { down, .. } => !*down,
                Event::Relative { .. } | Event::Absolute { .. } => true,
                _ => false,
            };
            if !keep {
                dropped.record(event);
            }
            keep
        });
        dropped
    }

    fn merge(&mut self, event: &Event) -> bool {
        for prior in self.events.iter_mut().rev() {
            match prior.merge(event) {
                Batch::Merged => return true,
                Batch::Skip => continue,
                Batch::Stop => break,
            }
        }
        false
    }

    fn edges(&self) -> usize {
        self.events
            .iter()
            .filter(|e| !matches!(e, Event::Text(_)))
            .count()
    }
}

pub(super) enum Work {
    Input(Input),
    Update(Box<dyn FnOnce(&mut Injector) + Send>),
}

#[derive(Default)]
struct Pending {
    commands: VecDeque<Work>,
    events: usize,
    updates: usize,
    active: Option<Instant>,
    dropped: Dropped,
    // Periodic maintenance (`Some(true)` = suspended, `Some(false)` = normal),
    // never a barrier between coalescing pointer moves.
    refresh: Option<bool>,
    closed: bool,
}

impl Pending {
    fn push(&mut self, work: Work) -> bool {
        if self.closed {
            return false;
        }
        match work {
            Work::Input(input) => {
                if self.commands.len() > MAX_EVENTS / PART + self.updates
                    && self
                        .active
                        .is_some_and(|at| input.queued.saturating_duration_since(at) >= MAX_AGE)
                {
                    self.reset();
                }
                self.append(input);
            }
            Work::Update(_) => {
                self.updates += 1;
                self.commands.push_back(work);
            }
        }
        if self.events > MAX_EVENTS || self.updates > MAX_COMMANDS {
            self.reset();
        }
        true
    }

    fn append(&mut self, input: Input) {
        let single = |e: &Event| !matches!(e, Event::Text(s) if s.chars().nth(1).is_some());
        if input.events.len() <= PART
            && input.events.iter().all(single)
            && !matches!(self.commands.back(), Some(Work::Input(_)))
        {
            self.events += input.edges();
            self.commands.push_back(Work::Input(input));
            return;
        }
        for event in input.events {
            if let Event::Text(text) = &event
                && !single(&event)
            {
                for ch in text.chars() {
                    self.append_event(Event::Text(ch.to_string()), input.received, input.queued);
                }
            } else {
                self.append_event(event, input.received, input.queued);
            }
        }
    }

    fn append_event(&mut self, event: Event, received: Option<Instant>, queued: Instant) {
        if let Some(Work::Input(batch)) = self.commands.back_mut() {
            if batch.merge(&event) {
                return;
            }
            if batch.events.len() < PART {
                self.events += usize::from(!matches!(event, Event::Text(_)));
                batch.events.push(event);
                return;
            }
        }
        self.events += usize::from(!matches!(event, Event::Text(_)));
        self.commands.push_back(Work::Input(Input {
            events: vec![event],
            received,
            queued,
        }));
    }

    fn reset(&mut self) {
        for work in &self.commands {
            if let Work::Input(batch) = work {
                for event in &batch.events {
                    self.dropped.record(event);
                }
            }
        }
        if self.updates >= MAX_COMMANDS {
            self.commands.clear();
            self.updates = 0;
        } else {
            self.commands.retain(|cmd| matches!(cmd, Work::Update(_)));
        }
        self.events = 0;
        self.commands
            .push_front(Work::Update(Box::new(Injector::release_keyboard_mouse)));
        self.updates += 1;
    }

    fn next(&mut self) -> Option<Work> {
        let work = self.commands.pop_front()?;
        match &work {
            Work::Input(input) => self.events -= input.edges(),
            Work::Update(_) => self.updates -= 1,
        }
        Some(work)
    }
}

#[derive(Default)]
pub(super) struct Queue {
    pending: Mutex<Pending>,
    wake: Condvar,
}

impl Queue {
    pub fn opening() -> Self {
        let queue = Self::default();
        queue
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active = Some(Instant::now());
        queue
    }

    pub fn push(&self, work: Work) -> bool {
        let accepted = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(work);
        self.wake.notify_one();
        accepted
    }

    pub fn revoke(&self, keyboard: bool, release: Work) {
        use butterpollo_input_policy::input::required_permission;
        use butterpollo_session::multiclient::is_keyboard_mouse;
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut remaining = 0;
        pending.commands.retain_mut(|work| {
            let Work::Input(batch) = work else {
                return true;
            };
            if keyboard {
                return false;
            }
            batch
                .events
                .retain(|event| !is_keyboard_mouse(required_permission(event)));
            remaining += batch.edges();
            !batch.events.is_empty()
        });
        pending.events = remaining;
        if pending.push(release) {
            pending.commands.rotate_right(1);
        }
        self.wake.notify_one();
    }

    pub fn close(&self) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.closed = true;
        pending
            .commands
            .retain(|work| matches!(work, Work::Update(_)));
        pending.events = 0;
        self.wake.notify_one();
    }

    pub fn record_drops(&self, dropped: Dropped) {
        if dropped.events != 0 {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.dropped.events += dropped.events;
            pending.dropped.characters += dropped.characters;
        }
    }

    pub fn refresh(&self, suspended: bool) -> (bool, Dropped) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending.refresh.replace(suspended).is_none() {
            self.wake.notify_one();
        }
        let stalled = pending
            .active
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(1));
        (stalled, std::mem::take(&mut pending.dropped))
    }

    pub fn next(&self, due: Option<Instant>) -> Option<(Option<Work>, Option<bool>)> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.active = None;
        while !pending.closed && pending.commands.is_empty() && pending.refresh.is_none() {
            if let Some(due) = due {
                let left = due.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                pending = self
                    .wake
                    .wait_timeout(pending, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            } else {
                pending = self
                    .wake
                    .wait(pending)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
        if pending.closed && pending.commands.is_empty() {
            return None;
        }
        pending.active = Some(Instant::now());
        Some((pending.next(), pending.refresh.take()))
    }
}
