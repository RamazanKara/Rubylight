//! Per-peer desktop input mailbox for macOS. Never holds the queue mutex while
//! posting `CGEvent`s or waiting for global key/button ordering.

use super::*;
use butterpollo_input_policy::input::Batch;
use butterpollo_session::input_dispatch::InputGate;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

// After a quarter second without service, drop stale presses instead of
// replaying old clicks.
const MAX_AGE: Duration = Duration::from_millis(250);
const MAX_EVENTS: usize = 1024;
/// Hard cap on queued `Event::Text` characters so slow steady progress cannot
/// grow heap memory without bound.
const MAX_TEXT_CHARS: usize = 16_384;
const MAX_WAITS: usize = 64;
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
    pub token: u64,
}

impl Input {
    /// Keep motion on both sides of each release so a drag releases at the
    /// intended position even after a stall.
    pub fn retain_releases(&mut self) -> Dropped {
        let mut dropped = Dropped::default();
        self.events.retain(|event| {
            let keep = match event {
                Event::Keyboard { down, .. } | Event::MouseButton { down, .. } => !*down,
                Event::Touch {
                    event: 2 | 4 | 6 | 7,
                    ..
                } => true,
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

    fn text_chars(&self) -> usize {
        self.events
            .iter()
            .map(|e| match e {
                Event::Text(text) => text.chars().count(),
                _ => 0,
            })
            .sum()
    }
}

/// Coalesced latest-value configuration slots for the worker thread. Never
/// grows unbounded and is never dropped by queue overflow resets.
#[derive(Default)]
pub(in crate::input) struct StateSlots {
    pub(in crate::input) gate: Option<InputGate>,
    pub(in crate::input) output: Option<String>,
    pub(in crate::input) stream_size: Option<(u32, u32)>,
    pub(in crate::input) hold_positions: Option<bool>,
    /// Preserves the mouse-button release of `hold_positions(true)` even if
    /// `hold_positions(false)` arrives before the worker drains slots.
    pub(in crate::input) release_mouse_on_hold: bool,
    pub(in crate::input) allowed: Option<bool>,
    pub(in crate::input) layout: Option<Option<crate::keylayout::Layout>>,
    pub(in crate::input) guide_pads: Option<Weak<GamepadThread>>,
}

impl StateSlots {
    fn is_empty(&self) -> bool {
        self.gate.is_none()
            && self.output.is_none()
            && self.stream_size.is_none()
            && self.hold_positions.is_none()
            && !self.release_mouse_on_hold
            && self.allowed.is_none()
            && self.layout.is_none()
            && self.guide_pads.is_none()
    }

    pub(super) fn apply(self, device: &mut Injector) {
        if let Some(gate) = self.gate {
            device.backend.set_gate(gate);
        }
        if let Some(output) = self.output {
            device.set_output(&output);
        }
        if let Some((width, height)) = self.stream_size {
            device.set_stream_size(width, height);
        }
        if self.release_mouse_on_hold && self.hold_positions == Some(false) {
            device.hold_positions(true);
        }
        if let Some(hold) = self.hold_positions {
            device.hold_positions(hold);
        }
        if let Some(allowed) = self.allowed {
            device.set_client_controller_allowed(allowed);
        }
        if let Some(layout) = self.layout {
            device.set_keyboard_layout(layout);
        }
        if let Some(pads) = self.guide_pads {
            device.input.share_for_guide(pads);
        }
    }
}

pub(super) enum Work {
    Input(Input),
    Release {
        keyboard: bool,
        notice: Option<handoff::ReleaseGuard>,
    },
    WaitRelease(Arc<handoff::Release>),
}

#[derive(Default)]
struct Pending {
    commands: VecDeque<Work>,
    state: StateSlots,
    events: usize,
    text_chars: usize,
    waits: usize,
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
                if self.commands.len() > MAX_EVENTS / PART + self.waits
                    && self
                        .active
                        .is_some_and(|at| input.queued.saturating_duration_since(at) >= MAX_AGE)
                {
                    self.reset();
                }
                let incoming_chars = input.text_chars();
                if self.text_chars.saturating_add(incoming_chars) > MAX_TEXT_CHARS {
                    for event in &input.events {
                        self.dropped.record(event);
                    }
                    self.reset();
                    return true;
                }
                self.append(input);
            }
            Work::Release { keyboard, notice } => {
                self.commands.push_back(Work::Release { keyboard, notice });
                return true;
            }
            Work::WaitRelease(release) => {
                while self.waits >= MAX_WAITS {
                    if let Some(pos) = self
                        .commands
                        .iter()
                        .position(|cmd| matches!(cmd, Work::WaitRelease(_)))
                    {
                        self.commands.remove(pos);
                        self.waits -= 1;
                    } else {
                        break;
                    }
                }
                self.waits += 1;
                self.commands.push_back(Work::WaitRelease(release));
                return true;
            }
        }
        if self.events > MAX_EVENTS || self.text_chars > MAX_TEXT_CHARS {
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
            self.text_chars += input.text_chars();
            self.commands.push_back(Work::Input(input));
            return;
        }
        for event in input.events {
            if let Event::Text(text) = &event
                && !single(&event)
            {
                for ch in text.chars() {
                    self.append_event(
                        Event::Text(ch.to_string()),
                        input.received,
                        input.queued,
                        input.token,
                    );
                }
            } else {
                self.append_event(event, input.received, input.queued, input.token);
            }
        }
    }

    fn append_event(
        &mut self,
        event: Event,
        received: Option<Instant>,
        queued: Instant,
        token: u64,
    ) {
        let chars = match &event {
            Event::Text(text) => text.chars().count(),
            _ => 0,
        };
        if let Some(Work::Input(batch)) = self.commands.back_mut()
            && batch.token == token
        {
            if batch.merge(&event) {
                return;
            }
            if batch.events.len() < PART {
                self.events += usize::from(!matches!(event, Event::Text(_)));
                self.text_chars += chars;
                batch.events.push(event);
                return;
            }
        }
        self.events += usize::from(!matches!(event, Event::Text(_)));
        self.text_chars += chars;
        self.commands.push_back(Work::Input(Input {
            events: vec![event],
            received,
            queued,
            token,
        }));
    }

    /// Drops queued input batches on overflow/stall while preserving coalesced
    /// state slots and every handoff release + notice.
    fn reset(&mut self) {
        for work in &self.commands {
            if let Work::Input(batch) = work {
                for event in &batch.events {
                    self.dropped.record(event);
                }
            }
        }
        self.commands.retain(|cmd| !matches!(cmd, Work::Input(_)));
        self.events = 0;
        self.text_chars = 0;
        if !matches!(
            self.commands.front(),
            Some(Work::Release { keyboard: true, .. })
        ) {
            self.commands.push_front(Work::Release {
                keyboard: true,
                notice: None,
            });
        }
    }

    fn next(&mut self) -> Option<Work> {
        let work = self.commands.pop_front()?;
        match &work {
            Work::Input(input) => {
                self.events -= input.edges();
                self.text_chars -= input.text_chars();
            }
            Work::Release { .. } => {}
            Work::WaitRelease(_) => self.waits -= 1,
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

    pub fn update_state(&self, update: impl FnOnce(&mut StateSlots)) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending.closed {
            return;
        }
        update(&mut pending.state);
        self.wake.notify_one();
    }

    pub fn revoke(&self, keyboard: bool, notice: Option<handoff::ReleaseGuard>) {
        use butterpollo_input_policy::input::required_permission;
        use butterpollo_session::multiclient::is_keyboard_mouse;
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut remaining_events = 0;
        let mut remaining_chars = 0;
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
            remaining_events += batch.edges();
            remaining_chars += batch.text_chars();
            !batch.events.is_empty()
        });
        pending.events = remaining_events;
        pending.text_chars = remaining_chars;
        if !pending.closed {
            pending
                .commands
                .push_front(Work::Release { keyboard, notice });
        }
        // If `pending.closed`, `notice` drops here and immediately wakes waiting peers.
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
            .retain(|work| matches!(work, Work::Release { .. }));
        pending.events = 0;
        pending.text_chars = 0;
        pending.waits = 0;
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

    pub fn next(&self, due: Option<Instant>) -> Option<(StateSlots, Option<Work>, Option<bool>)> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.active = None;
        while !pending.closed
            && pending.state.is_empty()
            && pending.commands.is_empty()
            && pending.refresh.is_none()
        {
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
        let state = std::mem::take(&mut pending.state);
        Some((state, pending.next(), pending.refresh.take()))
    }
}
