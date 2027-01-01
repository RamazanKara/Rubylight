//! The control loop keeps the controllers and cursor queries. One input thread
//! owns this peer's desktop devices, held keys, delayed releases and retries.

use super::*;
use std::sync::{Arc, Weak};
mod handoff;
mod queue;
use queue::{Input, Queue, Work};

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
struct Peaks(std::sync::Mutex<(Duration, Duration)>);

impl Peaks {
    fn record(&self, queued: Instant, started: Instant, injected: Instant) {
        let mut peaks = self.0.lock().unwrap();
        peaks.0 = peaks.0.max(started.saturating_duration_since(queued));
        peaks.1 = peaks.1.max(injected.saturating_duration_since(started));
    }

    fn take(&self) -> (Duration, Duration) {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

pub(super) struct Desktop {
    queue: Weak<Queue>,
    generation: u64,
    peaks: Arc<Peaks>,
    pub(super) received: Option<Instant>,
    pub(super) queued: bool,
    pub(super) allowed: bool,
}

impl Desktop {
    fn start(
        open: impl FnOnce() -> Injector + Send + 'static,
        delivered: impl Fn(&[Event], Option<Instant>, Instant) + Send + 'static,
    ) -> Result<Self> {
        let receive = Arc::new(Queue::opening());
        let queue = Arc::downgrade(&receive);
        let peaks = Arc::new(Peaks::default());
        let measured = peaks.clone();
        std::thread::Builder::new()
            .name("desktop-input".into())
            .spawn(move || {
                // Commands arriving during device discovery wait in this same
                // FIFO. No temporary injector can replay or lose a press.
                let mut device = open();
                #[cfg(not(test))]
                let _priority = crate::os_helpers::InputPriority::enter();
                // Finishing device discovery is progress too. A key that
                // arrived during a slow open is still the first real press.
                let mut progress = queue::Progress::opened();
                while let Some((next, refresh)) = receive.next(device.next_due()) {
                    let started = Instant::now();
                    match next {
                        Some(Work::Update(update)) => update(&mut device),
                        Some(Work::Input(mut batch)) => {
                            let Some(_turn) = crate::workstation::approval::try_console_input()
                            else {
                                continue;
                            };
                            device.follow_keyboard_layout();
                            let errors = Dispatch(&mut device)
                                .apply_if_current(&batch.events, || {
                                    progress.current(batch.queued, Instant::now())
                                })
                                .unwrap_or_else(|| {
                                    receive.record_drops(
                                        batch.retain_releases(device.touchpad_buttons),
                                    );
                                    if batch.events.is_empty() {
                                        return Vec::new();
                                    }
                                    // A long-press gesture cannot follow a stale release.
                                    // Send the up before moving beyond the drop target.
                                    let delay =
                                        std::mem::take(&mut device.input.policy.left_release_delay);
                                    let errors = device.apply_all(&batch.events);
                                    device.input.policy.left_release_delay = delay;
                                    errors
                                });
                            let injected = Instant::now();
                            measured.record(batch.queued, started, injected);
                            if !batch.events.is_empty() {
                                delivered(&batch.events, batch.received, injected);
                            }
                            for error in errors {
                                device.warn_delivery(error);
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
                    if let Err(error) = tick {
                        device.warn_delivery(error);
                    }
                }
                // Drop drains held keys, buttons and contacts on the same thread
                // and through the same routes that accepted their presses.
            })?;
        Ok(Self {
            queue,
            generation: 0,
            peaks,
            received: None,
            queued: false,
            allowed: true,
        })
    }

    pub(super) fn update(&self, op: impl FnOnce(&mut Injector) + Send + 'static) {
        if let Some(queue) = self.queue.upgrade() {
            queue.push(Work::Update(Box::new(op)));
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
        // Warnings::event logs the count and shows the existing InputBlocked
        // notice. Never log the player's actual keys or pasted text.
        const MESSAGE: &str = "Input injection failed. Keyboard, mouse or controller actions may be missing. Unlock the desktop and check the host’s input permissions.";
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
        if let Some(queue) = self.queue.upgrade() {
            queue.close();
        }
    }
}

impl Injector {
    /// Only ENet shares its control thread across players. Other callers still
    /// receive an injection result synchronously.
    pub fn new_control(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: Arc<butterpollo_session::session::Warnings>,
        delivered: impl Fn(&[Event], Option<Instant>, Instant) + Send + 'static,
    ) -> Result<Self> {
        let mut front = Self::prepare(output, profile, config, warnings.clone())?;
        let output = output.to_owned();
        let profile = gamepad_profile(profile);
        let policy = front.input.policy.clone();
        front.desktop = Some(Desktop::start(
            move || {
                let mut device = Self::with_policy(&output, profile, policy, warnings);
                // The control peer is already acquiring its controllers.
                // A shortcut during opening must not spawn a second transport.
                device.input.share_for_guide(Weak::new());
                device.start_virtual_devices();
                device
            },
            delivered,
        )?);
        Ok(front)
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
        // Warnings::event logs the first failure itself.
        self.input.warnings.event(
            "input_injection",
            format!(
                "Input injection failed ({error:#}). Unlock the desktop or check input permissions."
            ),
            butterpollo_session::session::EVENT_PERIOD,
        );
    }

    pub(super) fn dispatch_pass(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        let Some(worker) = &mut self.desktop else {
            return Dispatch(self).apply_all(events);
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
        let accepted = worker.queue.upgrade().is_some_and(|queue| {
            queue.push(Work::Input(Input {
                events: desktop,
                received: worker.received.take(),
                queued: Instant::now(),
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

#[cfg(test)]
mod tests;
