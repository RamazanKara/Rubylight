//! The ENet control loop keeps controllers and non-blocking cursor queries.
//! One desktop input worker thread owns this peer's `CGEvent` posting, held
//! keys, software key repeat, and delayed releases so WindowServer stalls never
//! block control packet reads or ACKs.

use super::*;
use butterpollo_session::input_dispatch::InputGate;
use std::sync::{Arc, Mutex, PoisonError, Weak};

mod handoff;
mod queue;
#[cfg(test)]
mod tests;

use queue::{Input, Queue, StateSlots, Work};

#[derive(Default)]
pub(super) struct DeliveryErrors {
    next: Option<Instant>,
    suppressed: u64,
}

impl DeliveryErrors {
    fn report(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|next| now < next) {
            self.suppressed += 1;
            return false;
        }
        self.summarize();
        self.next = Some(now + butterpollo_session::session::EVENT_PERIOD);
        true
    }

    fn summarize(&mut self) {
        let count = std::mem::take(&mut self.suppressed);
        if count > 0 {
            tracing::warn!(count, "additional desktop input failures");
        }
    }
}

impl Drop for DeliveryErrors {
    fn drop(&mut self) {
        self.summarize();
    }
}

#[derive(Default)]
struct Peaks(Mutex<(Duration, Duration)>);

impl Peaks {
    fn record(&self, queued: Instant, started: Instant, injected: Instant) {
        let mut peaks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        peaks.0 = peaks.0.max(started.saturating_duration_since(queued));
        peaks.1 = peaks.1.max(injected.saturating_duration_since(started));
    }

    fn take(&self) -> (Duration, Duration) {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub(super) struct Desktop {
    queue: Weak<Queue>,
    pub(super) gate: InputGate,
    generation: u64,
    peaks: Arc<Peaks>,
    pub(super) output: String,
    pub(super) received: Option<Instant>,
    pub(super) queued: bool,
    pub(super) allowed: bool,
}

impl Desktop {
    fn start(
        output: String,
        gate: InputGate,
        mut device: Injector,
        delivered: impl Fn(&[Event], Option<Instant>, Instant) + Send + 'static,
    ) -> Result<Self> {
        device.backend.set_gate(gate.clone());
        let receive = Arc::new(Queue::opening());
        let queue = Arc::downgrade(&receive);
        let peaks = Arc::new(Peaks::default());
        let measured = peaks.clone();
        std::thread::Builder::new()
            .name("desktop-input".into())
            .spawn(move || {
                // SAFETY: sets QoS class on the newly spawned input worker thread.
                unsafe {
                    libc::pthread_set_qos_class_self_np(
                        libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
                        0,
                    );
                }
                let mut progress = queue::Progress::opened();
                while let Some((state, next, refresh)) = receive.next(device.worker_next_due()) {
                    let started = Instant::now();
                    state.apply(&mut device);
                    match next {
                        Some(Work::Release { keyboard, notice }) => {
                            if keyboard {
                                device.release_keyboard_mouse();
                            } else {
                                device.release_mouse();
                            }
                            if let Some(notice) = notice {
                                notice.finish();
                            }
                        }
                        Some(Work::WaitRelease(release)) => {
                            if !release.wait() {
                                tracing::warn!(
                                    "previous input holder did not release within 100 ms"
                                );
                            }
                        }
                        Some(Work::Input(mut batch)) => {
                            device.follow_keyboard_layout();
                            device.backend.set_batch_token(batch.token);
                            let errors = device
                                .apply_positions_if_current(&batch.events, || {
                                    progress.current(batch.queued, Instant::now())
                                })
                                .unwrap_or_else(|| {
                                    receive.record_drops(batch.retain_releases());
                                    if batch.events.is_empty() {
                                        return Vec::new();
                                    }
                                    let delay =
                                        std::mem::take(&mut device.input.policy.left_release_delay);
                                    let errors = device.apply_positions(&batch.events);
                                    device.input.policy.left_release_delay = delay;
                                    errors
                                });
                            let injected = Instant::now();
                            measured.record(batch.queued, started, injected);
                            if !batch.events.is_empty() {
                                delivered(&batch.events, batch.received, injected);
                            }
                            for error in errors {
                                if error.to_string() != backend::REVOKED_INPUT_ERROR {
                                    device.warn_delivery(error);
                                }
                            }
                        }
                        None => {}
                    }
                    let tick = match refresh {
                        Some(true) => device.flush_suspended(),
                        Some(false) => device.refresh(),
                        None => device.due(),
                    };
                    progress.finished(started, Instant::now());
                    if let Err(error) = tick
                        && error.to_string() != backend::REVOKED_INPUT_ERROR
                    {
                        device.warn_delivery(error);
                    }
                }
                // Drop releases held keys and buttons on this worker thread.
            })?;
        Ok(Self {
            queue,
            gate,
            generation: 0,
            peaks,
            output,
            received: None,
            queued: false,
            allowed: true,
        })
    }

    pub(super) fn update_state(&self, op: impl FnOnce(&mut StateSlots)) {
        if let Some(queue) = self.queue.upgrade() {
            queue.update_state(op);
        }
    }

    pub(super) fn enqueue_release(&self, keyboard: bool) {
        if let Some(queue) = self.queue.upgrade() {
            queue.push(Work::Release {
                keyboard,
                notice: None,
            });
        }
    }

    pub(super) fn refresh(
        &self,
        suspended: bool,
        warnings: &butterpollo_session::session::Warnings,
    ) {
        let (stalled, dropped) = self
            .queue
            .upgrade()
            .map(|queue| queue.refresh(suspended))
            .unwrap_or((true, queue::Dropped::default()));
        const MESSAGE: &str = "Input injection failed. Keyboard, mouse or controller actions may be missing. Check that Rubylight is allowed in System Settings, Privacy & Security, Accessibility.";
        if dropped.events != 0 {
            warnings.event(
                "input_injection",
                format!(
                    "{MESSAGE} Dropped {} input events including {} text characters.",
                    dropped.events, dropped.characters
                ),
                butterpollo_session::session::EVENT_PERIOD,
            );
        } else if stalled {
            warnings.event(
                "input_injection",
                MESSAGE,
                butterpollo_session::session::EVENT_PERIOD,
            );
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.gate.close();
        if let Some(queue) = self.queue.upgrade() {
            queue.close();
        }
    }
}

impl Injector {
    /// Creates a control-loop injector whose desktop `CGEvent` delivery runs on
    /// a dedicated `"desktop-input"` worker thread. Other callers (`new`,
    /// `new_options`, `new_options_reported`) stay synchronous.
    pub fn new_control(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: Arc<butterpollo_session::session::Warnings>,
        delivered: impl Fn(&[Event], Option<Instant>, Instant) + Send + 'static,
    ) -> Result<Self> {
        let double_click = system_double_click_interval();
        Self::new_control_with(
            output,
            profile,
            config,
            warnings,
            crate::permission::post_events,
            || Ok(Box::new(CgEventSink::open()?)),
            || Ok(Box::new(CgEventSink::open()?)),
            display_rect::live_outputs,
            double_click,
            Instant::now,
            input_dispatch::DEFAULT_SYNTHETIC_TAP_HOLD,
            delivered,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_control_with(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: Arc<butterpollo_session::session::Warnings>,
        has_permission: fn() -> bool,
        make_front_sink: impl FnOnce() -> Result<Box<dyn EventSink>>,
        make_worker_sink: impl FnOnce() -> Result<Box<dyn EventSink>>,
        enumerate: DisplayEnumerator,
        double_click_interval: Duration,
        now: fn() -> Instant,
        synthetic_tap_hold: Duration,
        delivered: impl Fn(&[Event], Option<Instant>, Instant) + Send + 'static,
    ) -> Result<Self> {
        let mut front = Self::open_with(
            output,
            profile,
            config,
            warnings.clone(),
            has_permission,
            make_front_sink,
            enumerate,
            double_click_interval,
            now,
            synthetic_tap_hold,
        )?;
        // Open the worker's injector synchronously so sink creation errors fail
        // `new_control` immediately instead of leaving a silently dead worker.
        let mut device = Self::open_with(
            output,
            profile,
            config,
            warnings,
            has_permission,
            make_worker_sink,
            enumerate,
            double_click_interval,
            now,
            synthetic_tap_hold,
        )?;
        // The control peer owns controller acquisition; a shortcut during
        // opening must not spawn a second transport.
        device.input.share_for_guide(Weak::new());
        let gate = InputGate::new();
        front.backend.set_gate(gate.clone());
        front.desktop = Some(Desktop::start(output.to_owned(), gate, device, delivered)?);
        Ok(front)
    }

    /// Installs the session's shared atomic revocation gate so kick, revoke,
    /// expiry, Leave, permission loss, and session stop refuse worker delivery at once.
    pub fn set_input_gate(&mut self, gate: InputGate) {
        let gate = gate.for_worker();
        self.backend.set_gate(gate.clone());
        if let Some(worker) = &mut self.desktop {
            worker.gate = gate.clone();
            worker.update_state(|state| state.gate = Some(gate));
        }
    }

    /// Longest enqueue-to-worker wait and longest injection in this window.
    pub fn take_desktop_peaks(&self) -> (Duration, Duration) {
        self.desktop
            .as_ref()
            .map(|worker| worker.peaks.take())
            .unwrap_or_default()
    }

    pub fn begin_input_pass(&mut self, received: Option<Instant>) {
        if let Some(worker) = &mut self.desktop {
            worker.received = received;
            worker.queued = false;
        }
    }

    pub fn queued_desktop_input(&self) -> bool {
        self.desktop.as_ref().is_some_and(|worker| worker.queued)
    }

    pub(super) fn warn_delivery(&mut self, error: anyhow::Error) {
        if !self.delivery_errors.report(Instant::now()) {
            return;
        }
        self.input.warnings.event(
            "input_injection",
            format!(
                "Input injection failed ({error:#}). Keyboard, mouse, touch or pen actions may be missing. Check that Rubylight is allowed in System Settings, Privacy & Security, Accessibility."
            ),
            butterpollo_session::session::EVENT_PERIOD,
        );
    }

    pub(super) fn dispatch_pass(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        let Some(worker) = &mut self.desktop else {
            return self.apply_positions(events);
        };
        if events.is_empty() {
            return Vec::new();
        }
        if events.iter().all(input_dispatch::is_gamepad_event) {
            return Dispatch(self).apply_all(events);
        }
        let (pads, desktop): (Vec<_>, Vec<_>) = events
            .iter()
            .cloned()
            .partition(input_dispatch::is_gamepad_event);
        worker.follow_transfers();
        let token = worker.gate.snapshot();
        let accepted = worker.queue.upgrade().is_some_and(|queue| {
            queue.push(Work::Input(Input {
                events: desktop,
                received: worker.received.take(),
                queued: Instant::now(),
                token,
            }))
        });
        worker.queued = accepted;
        let mut errors = if pads.is_empty() {
            Vec::new()
        } else {
            Dispatch(self).apply_all(&pads)
        };
        if !accepted {
            errors.push(anyhow::anyhow!("desktop input thread stopped"));
        }
        errors
    }
}
