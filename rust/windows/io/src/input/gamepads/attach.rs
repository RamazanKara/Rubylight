//! Virtual gamepad profile selection, USB/IP attachment, and fallback warnings for [`Gamepads`].

use super::*;
use butterpollo_session::gamepad_thread::LOST_SPAN;

const USB_DRIVER: &str = if cfg!(windows) {
    "usbip-win2"
} else {
    "Linux USB/IP"
};
const HID_HELP: &str = if cfg!(windows) {
    "Run Rubylight setup again to update the gamepad driver, then reconnect."
} else {
    "Load uhid and check access to /dev/uhid, then reconnect."
};
const USB_MISSING: &str = if cfg!(windows) {
    "usbip-win2 is not installed"
} else {
    "the host cannot access the vhci_hcd attach interface"
};
#[cfg(target_os = "linux")]
const USB_HELP: &str = "Check that the vhci_hcd module is loaded and that Rubylight has access to its attach interface, then reconnect.";

fn deck_issue(error: &anyhow::Error) -> String {
    #[cfg(windows)]
    let help = "Check that usbip-win2 is installed and working, then reconnect.";
    #[cfg(target_os = "linux")]
    let help = USB_HELP;
    format!(
        "Steam Deck controller unavailable ({error:#}); the Deck's controls arrive as a virtual pad. {help}"
    )
}

fn switch_issue(error: &anyhow::Error, forced: bool) -> String {
    #[cfg(windows)]
    let help = "Install usbip-win2 on the host and check that it works, then reconnect.";
    #[cfg(target_os = "linux")]
    let help = USB_HELP;
    let instead = if forced {
        if cfg!(windows) {
            "the controller does not work until it does"
        } else {
            "the selected controller needs USB/IP"
        }
    } else {
        "the controller arrives as a Switch Pro controller instead"
    };
    format!("Switch 2 Pro Controller unavailable ({error:#}); {instead}. {help}")
}

#[cfg(windows)]
fn dualsense_issue(error: &anyhow::Error, _forced: bool) -> String {
    format!(
        "DualSense waveform haptics unavailable ({error:#}). Install usbip-win2 on the host and reconnect. Automatic controller selection keeps ordinary rumble and adaptive triggers through the VHF driver."
    )
}

#[cfg(target_os = "linux")]
fn dualsense_issue(error: &anyhow::Error, forced: bool) -> String {
    let help = USB_HELP;
    if forced {
        format!("DualSense USB input and haptics are unavailable ({error:#}). {help}")
    } else {
        format!(
            "DualSense waveform haptics unavailable ({error:#}). The virtual DualSense keeps rumble and adaptive triggers through UHID. {help}"
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::input) enum AttachKind {
    Deck,
    Switch2,
    DualSense,
    Vhid,
}

pub(super) enum AttachOutcome {
    SteamNotRunning,
    Deck(Result<UsbDeck>),
    Switch2(Result<UsbSwitch2>),
    DualSense(Result<UsbDualSense>),
    Vhid {
        kind: rubylight_vgamepad_proto::vhid_pad::PadKind,
        result: Result<vhid_pad::VhidPad>,
    },
}

pub(in crate::input) struct CompletedAttach {
    pub(super) kind: AttachKind,
    pub(super) id: u16,
    pub(super) generation: u64,
    pub(super) outcome: AttachOutcome,
}

/// How often the USB/IP pads' connections are looked at. A pad found without one twice in a
/// row has lost it: usbip-win2 may just be importing a new one.
pub(super) const USB_CHECK: Duration = Duration::from_secs(1);

impl Gamepads {
    fn next_generation(&mut self) -> u64 {
        self.next_attach_gen += 1;
        self.next_attach_gen
    }

    pub(super) fn cancel_attach(&mut self, kind: AttachKind, id: u16) {
        self.attaching.remove(&(kind, id));
        if let Some(cancel) = self.attach_cancels.remove(&(kind, id)) {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(super) fn retain_attaching_active(&mut self, active: u16) {
        self.attaching.retain(|(_, i), _| active & (1 << *i) != 0);
        self.attach_cancels.retain(|(_, i), cancel| {
            let keep = active & (1 << *i) != 0;
            if !keep {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            keep
        });
    }

    pub(super) fn cancel_all_attaches(&mut self) {
        self.attaching.clear();
        for cancel in self.attach_cancels.values() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        self.attach_cancels.clear();
    }

    fn spawn_attach(
        &mut self,
        kind: AttachKind,
        id: u16,
        work: impl FnOnce(std::sync::Arc<std::sync::atomic::AtomicBool>) -> AttachOutcome
        + Send
        + 'static,
    ) -> Result<()> {
        self.cancel_attach(kind, id);
        let generation = self.next_generation();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.attaching.insert((kind, id), generation);
        self.attach_cancels
            .insert((kind, id), std::sync::Arc::clone(&cancel));
        let attaches = std::sync::Arc::clone(&self.attaches);
        let attach_pending = std::sync::Arc::clone(&self.attach_pending);
        let wake = self.wake.clone();
        std::thread::Builder::new()
            .name("usbip-attach".into())
            .spawn(move || {
                let outcome = work(cancel);
                {
                    let mut queue = attaches.lock().unwrap();
                    queue.push_back(CompletedAttach {
                        kind,
                        id,
                        generation,
                        outcome,
                    });
                    attach_pending.store(true, std::sync::atomic::Ordering::Release);
                }
                if let Some(wake) = wake {
                    wake();
                }
            })
            .map(|_| ())
            .map_err(|error| {
                self.cancel_attach(kind, id);
                anyhow::anyhow!(error).context("could not spawn USB/IP attachment thread")
            })
    }

    /// Removes controller `id`'s temporary VHF pad before switching to a USB/IP pad.
    /// Preserves `self.states` so [`Self::finish_attaches`] can seed the newly attached
    /// USB/IP pad with any controls already held across the handoff.
    /// A failed non-driver-lost unplug strands the VHF slot rather than failing
    /// and leaving the controller stuck in an attach/detach loop.
    pub(super) fn retire_vhf_for_usbip(&mut self, id: u16) {
        let Some(global) = self.active.get(&id).copied() else {
            return;
        };
        self.stick_touch.remove(&id);
        let profile = self.profiles.remove(&id);
        self.log_and_reset_slot_feedback(id, global, profile);
        self.active.remove(&id);
        #[cfg(windows)]
        self.sight.gone(id, &self.warnings);
        self.ps_reports.remove(&id);
        self.xinput_players.remove(&id);
        self.last_submitted_state.remove(&id);
        self.recreated_at.remove(&id);
        self.dropped.remove(&id);
        self.last_feedback.remove(&id);
        self.feedback_failures.remove(&id);
        self.pointers.retain(|(pad, _), _| u16::from(*pad) != id);
        match self.backend.unplug(u32::from(global)) {
            Ok(()) => {
                SLOTS.lock().unwrap()[global as usize] = false;
            }
            Err(error) => {
                if gamepad_backend::driver_lost(&error) {
                    self.lost = true;
                    SLOTS.lock().unwrap()[global as usize] = false;
                } else {
                    STRANDED.lock().unwrap().insert(global);
                    tracing::warn!(
                        controller = id,
                        slot = global,
                        error = format!("{error:#}"),
                        "virtual controller removal failed while switching to USB/IP pad"
                    );
                }
            }
        }
    }

    /// Queues a client motion-enable request when an async USB/IP pad attaches for a controller
    /// that announced accelerometer or gyroscope capabilities, or unconditionally for a virtual
    /// Steam Deck (`DeckPad`) so Game Mode clients that omit motion on arrival to keep Xbox
    /// fallback (#221) activate their direct hidraw Deck reader once the Deck attaches.
    pub(super) fn queue_motion_request(&mut self, id: u16) {
        let capabilities = self.arrivals.get(&id).map_or(0, |&(_, c)| c);
        let capabilities = self.motion_capabilities(id, capabilities);
        if capabilities & 0x30 != 0 {
            let request = (id as u8, capabilities);
            if !self.pending_motion_requests.contains(&request) {
                self.pending_motion_requests.push(request);
            }
        }
    }

    /// A client may only send changes. Seed a newly attached pad with the
    /// current controls (applying Guide chord emulation and optionally back-grip remapping),
    /// without replaying old presses.
    fn initial_pad_state(&mut self, id: u16, apply_grips: bool) -> Option<Event> {
        let guide = self.guide_override == Some(id);
        let mut state = if let Some((event, back)) = self.states.get_mut(&id) {
            let mut state = event.clone();
            if let Event::Controller {
                buttons,
                left_trigger,
                right_trigger,
                ..
            } = &mut state
            {
                *buttons = back.update_with_chord(
                    *buttons,
                    self.started.elapsed(),
                    self.policy.back_button_timeout,
                    self.policy.guide_button_chord.buttons(),
                );
                if apply_grips {
                    let (b, lt, rt) =
                        self.policy
                            .map_back_grips(*buttons, *left_trigger, *right_trigger);
                    *buttons = b;
                    *left_trigger = lt;
                    *right_trigger = rt;
                }
            }
            state
        } else if guide {
            Event::Controller {
                id,
                active: 1 << id,
                buttons: 0,
                left_trigger: 0,
                right_trigger: 0,
                sticks: [0; 4],
            }
        } else {
            return None;
        };
        if guide && let Event::Controller { buttons, .. } = &mut state {
            *buttons |= butterpollo_input_policy::guide_hotkey::GUIDE_BUTTON_BIT;
        }
        Some(state)
    }

    pub(super) fn initial_dualsense_state(&mut self, id: u16) -> Option<Event> {
        self.initial_pad_state(id, true)
    }

    pub(super) fn initial_usb_state(&mut self, id: u16) -> Option<Event> {
        self.initial_pad_state(id, false)
    }

    pub(super) fn initial_vhf_state(&mut self, id: u16) -> Option<Event> {
        let apply_grips = !self.preserves_native_paddles(id);
        self.initial_pad_state(id, apply_grips)
    }

    /// Applies any USB/IP pads whose background attachment finished since the last tick.
    pub(super) fn finish_attaches(&mut self) -> Result<()> {
        use butterpollo_input_policy::input_policy::{
            USBIP_DUALSENSE, USBIP_SWITCH2, VHF_DUALSENSE,
        };
        if !self
            .attach_pending
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        self.reconciled = None;
        let completed: Vec<_> = {
            let mut queue = self.attaches.lock().unwrap();
            self.attach_pending
                .store(false, std::sync::atomic::Ordering::Release);
            queue.drain(..).collect()
        };
        let mut forced_error = None;
        for item in completed {
            let current = self.attaching.get(&(item.kind, item.id)).copied();
            if current != Some(item.generation) {
                match item.outcome {
                    AttachOutcome::Deck(Ok(pad)) => self.detach_usb_pad(item.id, pad),
                    AttachOutcome::Switch2(Ok(pad)) => self.detach_usb_pad(item.id, pad),
                    AttachOutcome::DualSense(Ok(pad)) => self.detach_usb_pad(item.id, pad),
                    AttachOutcome::Vhid {
                        result: Ok(pad), ..
                    } => self.detach_usb_pad(item.id, pad),
                    _ => {}
                }
                continue;
            }
            self.attaching.remove(&(item.kind, item.id));
            self.attach_cancels.remove(&(item.kind, item.id));
            let id = item.id;
            match item.outcome {
                AttachOutcome::SteamNotRunning => {
                    tracing::info!(
                        controller = id,
                        "Steam is not running; the Steam Deck's controls use a virtual pad"
                    );
                    self.deck_failed.insert(id);
                }
                AttachOutcome::Deck(Ok(deck)) => {
                    self.warnings.clear("input_steam_deck");
                    tracing::info!(
                        controller = id,
                        port = deck.port(),
                        waveform = self.arrivals.get(&id).is_some_and(|(_, caps)| caps
                            & butterpollo_input_policy::haptics::CAPABILITY
                            != 0),
                        "Steam Deck controller attached through {USB_DRIVER}"
                    );
                    self.retire_vhf_for_usbip(id);
                    self.forget_steam_fallback(id);
                    if let Some(state) = self.initial_usb_state(id) {
                        deck.apply(&state);
                    }
                    if let Some(old) = self.decks.insert(id, deck) {
                        self.detach_usb_pad(id, old);
                    }
                    self.queue_motion_request(id);
                }
                AttachOutcome::Deck(Err(error)) => {
                    self.warnings.set("input_steam_deck", deck_issue(&error));
                    self.deck_failed.insert(id);
                }
                AttachOutcome::Switch2(Ok(pad)) => {
                    self.warnings.clear("input_switch2");
                    tracing::info!(
                        controller = id,
                        port = pad.port(),
                        waveform = self.arrivals.get(&id).is_some_and(|(_, caps)| caps
                            & butterpollo_input_policy::haptics::CAPABILITY
                            != 0),
                        "Switch 2 Pro Controller attached through {USB_DRIVER}"
                    );
                    self.retire_vhf_for_usbip(id);
                    self.forget_steam_fallback(id);
                    if let Some(state) = self.initial_usb_state(id) {
                        pad.apply(&state);
                    }
                    if let Some(old) = self.switch2s.insert(id, pad) {
                        self.detach_usb_pad(id, old);
                    }
                    self.restore_battery(id);
                    self.queue_motion_request(id);
                }
                AttachOutcome::Switch2(Err(error)) => {
                    let forced = self.profile == USBIP_SWITCH2;
                    self.switch2_failed.insert(id);
                    tracing::warn!(
                        controller = id,
                        error = format!("{error:#}"),
                        "Switch 2 Pro Controller attachment failed"
                    );
                    self.warnings
                        .set("input_switch2", switch_issue(&error, forced));
                    if forced {
                        self.states.remove(&id);
                        forced_error.get_or_insert(error);
                    }
                }
                AttachOutcome::DualSense(Ok(pad)) => {
                    self.retire_vhf_for_usbip(id);
                    if let Some((kind, caps)) = self.arrivals.get(&id).copied() {
                        pad.capabilities(caps);
                        self.note_steam_controls(id, kind, caps, VHF_DUALSENSE);
                    }
                    if let Some(wake) = &self.wake {
                        pad.set_wake(std::sync::Arc::clone(wake));
                    }
                    if let Some(state) = self.initial_dualsense_state(id) {
                        pad.apply(&state);
                    }
                    if let Some(old) = self.dualsenses.insert(id, pad) {
                        self.detach_dualsense(id, old);
                    }
                    self.restore_battery(id);
                    self.queue_motion_request(id);
                    self.warnings.clear("input_dualsense");
                    tracing::info!(
                        controller = id,
                        profile = "usbip_ds5",
                        waveform = self.arrivals.get(&id).is_some_and(|(_, caps)| caps
                            & butterpollo_input_policy::haptics::CAPABILITY
                            != 0),
                        "Composite DualSense HID and audio attached through {USB_DRIVER}"
                    );
                }
                AttachOutcome::DualSense(Err(error)) => {
                    let forced = self.profile == USBIP_DUALSENSE;
                    self.dualsense_failed.insert(id);
                    self.warnings
                        .set("input_dualsense", dualsense_issue(&error, forced));
                    if forced {
                        self.states.remove(&id);
                        forced_error.get_or_insert(error);
                    }
                }
                AttachOutcome::Vhid {
                    kind,
                    result: Ok(mut pad),
                } => {
                    if let Some((arrival_kind, caps)) = self.arrivals.get(&id).copied() {
                        pad.set_dual_touch(caps & CCAP_DUAL_TOUCHPAD != 0);
                        if kind.is_dualsense_family() {
                            self.note_steam_controls(id, arrival_kind, caps, VHF_DUALSENSE);
                        } else {
                            self.forget_steam_fallback(id);
                        }
                    } else {
                        self.forget_steam_fallback(id);
                    }
                    self.retire_vhf_for_usbip(id);
                    // DualSense maps back grips (no native paddles); DualSense Edge and Steam
                    // Deck expose native paddles directly.
                    let initial = if kind == rubylight_vgamepad_proto::vhid_pad::PadKind::DualSense
                    {
                        self.initial_dualsense_state(id)
                    } else {
                        self.initial_usb_state(id)
                    };
                    if let Some(state) = initial {
                        pad.apply(&state);
                    }
                    tracing::info!(
                        controller = id,
                        backend = "rubylight_vhid",
                        kind = ?kind,
                        "virtual controller attached through rubylight_vhid"
                    );
                    if kind == rubylight_vgamepad_proto::vhid_pad::PadKind::SteamDeck {
                        self.warnings.clear("input_steam_deck");
                    } else {
                        self.warnings.clear("input_dualsense");
                    }
                    if let Some(old) = self.vhid_pads.insert(id, pad) {
                        self.detach_usb_pad(id, old);
                    }
                    self.restore_battery(id);
                    self.queue_motion_request(id);
                }
                AttachOutcome::Vhid {
                    kind,
                    result: Err(error),
                } => {
                    self.vhid_failed.insert(id);
                    if kind == rubylight_vgamepad_proto::vhid_pad::PadKind::SteamDeck {
                        self.deck_failed.insert(id);
                    }
                    tracing::warn!(
                        controller = id,
                        kind = ?kind,
                        error = format!("{error:#}"),
                        "rubylight_vhid controller attachment failed; staying on VHF"
                    );
                }
            }
        }
        forced_error.map_or(Ok(()), Err)
    }

    /// Counts controller `id`'s attach of `kind` as failed: the same warning, and the same pad
    /// instead.
    fn fail_attach(&mut self, kind: AttachKind, id: u16, error: anyhow::Error) -> Result<()> {
        self.cancel_attach(kind, id);
        let generation = self.next_generation();
        self.attaching.insert((kind, id), generation);
        self.attaches.lock().unwrap().push_back(CompletedAttach {
            kind,
            id,
            generation,
            outcome: match kind {
                AttachKind::Deck => AttachOutcome::Deck(Err(error)),
                AttachKind::Switch2 => AttachOutcome::Switch2(Err(error)),
                AttachKind::DualSense => AttachOutcome::DualSense(Err(error)),
                AttachKind::Vhid => AttachOutcome::Vhid {
                    kind: rubylight_vgamepad_proto::vhid_pad::PadKind::DualSense,
                    result: Err(error),
                },
            },
        });
        self.attach_pending
            .store(true, std::sync::atomic::Ordering::Release);
        self.finish_attaches()
    }

    /// Finds USB/IP pads whose connection to usbip-win2 broke. Windows unplugged them, and the
    /// driver itself tries to attach them again only about half a minute later.
    pub(super) fn replace_unlinked_usb_pads(&mut self, now: Instant) -> Result<()> {
        if self
            .usb_checked_at
            .is_some_and(|at| now.saturating_duration_since(at) < USB_CHECK)
        {
            return Ok(());
        }
        self.usb_checked_at = Some(now);
        let decks = self.decks.iter().filter(|(_, pad)| !pad.linked());
        let switch2s = self.switch2s.iter().filter(|(_, pad)| !pad.linked());
        let dualsenses = self.dualsenses.iter().filter(|(_, pad)| !pad.linked());
        let unlinked: BTreeSet<u16> = decks
            .map(|(&id, _)| id)
            .chain(switch2s.map(|(&id, _)| id))
            .chain(dualsenses.map(|(&id, _)| id))
            .collect();
        let before = std::mem::replace(&mut self.usb_unlinked, unlinked);
        let lost: Vec<u16> = before.intersection(&self.usb_unlinked).copied().collect();
        let mut result = Ok(());
        for id in lost {
            result = result.and(self.replace_usb_pad(id, now));
        }
        result
    }

    /// Takes out controller `id`'s USB/IP pad and gives it one that works: the same kind
    /// attached again, or what a failed attach gives when the last loss was within
    /// [`LOST_SPAN`].
    fn replace_usb_pad(&mut self, id: u16, now: Instant) -> Result<()> {
        let kind = if let Some(pad) = self.decks.remove(&id) {
            self.detach_usb_pad(LOST_PAD, pad);
            AttachKind::Deck
        } else if let Some(pad) = self.switch2s.remove(&id) {
            self.detach_usb_pad(LOST_PAD, pad);
            AttachKind::Switch2
        } else if let Some(pad) = self.dualsenses.remove(&id) {
            self.detach_usb_pad(LOST_PAD, pad);
            AttachKind::DualSense
        } else {
            return Ok(());
        };
        self.reconciled = None;
        self.usb_unlinked.remove(&id);
        self.usb_stopped.push(id);
        let again = self
            .usb_lost_at
            .insert(id, now)
            .is_none_or(|last| now.saturating_duration_since(last) >= LOST_SPAN);
        let system = if cfg!(windows) { "Windows" } else { "Linux" };
        tracing::warn!(
            controller = id,
            ?kind,
            again,
            "a controller attached through {USB_DRIVER} lost its connection to {system}"
        );
        if !again {
            self.fail_attach(
                kind,
                id,
                anyhow::anyhow!("it lost its connection to {system} twice within a minute"),
            )?;
        }
        if !self.ensure_switch2(id)? && !self.ensure_deck(id)? {
            self.ensure_inner(id, !self.states.contains_key(&id))?;
        }
        // What is held now, on the virtual pad it plays on meanwhile or from here on.
        if self.active.contains_key(&id) && self.states.contains_key(&id) {
            self.submit_guide_target(id)?;
        }
        Ok(())
    }

    fn usbip_present(&self) -> bool {
        #[cfg(test)]
        if let Some(present) = self.vhid_test_usbip_present {
            return present;
        }
        #[cfg(windows)]
        {
            super::usbip_pad::usbip_available_cached()
        }
        #[cfg(not(windows))]
        {
            UsbipDriver::find().is_some()
        }
    }

    fn spawn_vhid_attach(
        &mut self,
        id: u16,
        kind: rubylight_vgamepad_proto::vhid_pad::PadKind,
    ) -> bool {
        if id >= 16
            || !self.policy.native_hid_pads
            || self.vhid_failed.contains(&id)
            || self.attaching.contains_key(&(AttachKind::Vhid, id))
        {
            return false;
        }
        let Some(opener) = self.vhid_opener.clone() else {
            return false;
        };
        // Wait for any earlier SwDeviceClose on this slot so reused `{Kind}_{slot}` instance IDs
        // never collide with ERROR_ALREADY_EXISTS during rapid unplug/replug.
        self.wait_detach_before_plug(id);
        if let Err(error) = self.spawn_attach(AttachKind::Vhid, id, move |cancel| {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return AttachOutcome::Vhid {
                    kind,
                    result: Err(anyhow::anyhow!("rubylight_vhid attachment cancelled")),
                };
            }
            let result = vhid_pad::VhidPad::open(&opener, kind, id as u8, &cancel);
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                drop(result);
                return AttachOutcome::Vhid {
                    kind,
                    result: Err(anyhow::anyhow!("rubylight_vhid attachment cancelled")),
                };
            }
            AttachOutcome::Vhid { kind, result }
        }) {
            self.vhid_failed.insert(id);
            tracing::warn!(
                controller = id,
                kind = ?kind,
                error = format!("{error:#}"),
                "could not spawn rubylight_vhid attachment thread; staying on VHF"
            );
            return false;
        }
        true
    }

    /// Attaches a real Steam Deck controller for a Steam Deck client when
    /// the `steam_deck_controller` setting and the host allow it. Returns
    /// whether controller `id` is one.
    pub(super) fn ensure_deck(&mut self, id: u16) -> Result<bool> {
        use butterpollo_input_policy::input_policy::{
            DeckPad, USBIP_DUALSENSE, USBIP_SWITCH2, VIGEM_X360, XINPUT_X360, wants_steam_deck,
        };
        // A pad chosen by name is the one every client gets.
        if matches!(
            self.profile,
            USBIP_DUALSENSE
                | USBIP_SWITCH2
                | VIGEM_X360
                | VIGEM_DS4
                | VHF_STEAM_CONTROLLER
                | XINPUT_X360
        ) {
            return Ok(false);
        }
        if self.decks.contains_key(&id)
            || self
                .vhid_pads
                .get(&id)
                .is_some_and(|p| p.kind() == rubylight_vgamepad_proto::vhid_pad::PadKind::SteamDeck)
        {
            return Ok(true);
        }
        let mode = self.policy.steam_deck;
        if mode == DeckPad::VirtualPad {
            let arrival = self.arrivals.get(&id).copied();
            let identity = self.identities.get(&id).copied();
            if self.deck_failed.insert(id)
                && self.policy.mice_left_out
                && wants_steam_deck(self.profile, DeckPad::Auto, arrival, identity)
            {
                mouse_removal::warn(&self.warnings);
            }
            return Ok(false);
        }
        if !wants_steam_deck(
            self.profile,
            mode,
            self.arrivals.get(&id).copied(),
            self.identities.get(&id).copied(),
        ) || self.deck_failed.contains(&id)
            || self.switch2s.contains_key(&id)
            || self.attaching.contains_key(&(AttachKind::Switch2, id))
            || self.attaching.contains_key(&(AttachKind::Deck, id))
        {
            return Ok(false);
        }
        self.wait_detach_before_plug(id);
        // No silent switch: attach Steam Deck through rubylight_vhid only when explicitly
        // opted in (`native_hid_pads = true`), usbip-win2 is absent, and rubylight_vhid is staged.
        // Spawns asynchronously so the gamepad worker thread never blocks on PnP start.
        if self.policy.native_hid_pads
            && !self.usbip_present()
            && self.vhid_opener.is_some()
            && !self.vhid_failed.contains(&id)
        {
            if self.attaching.contains_key(&(AttachKind::Vhid, id)) {
                return Ok(false);
            }
            if mode == DeckPad::Auto && !(self.steam_running)() {
                tracing::info!(
                    controller = id,
                    "Steam is not running; the Steam Deck's controls use a virtual pad"
                );
                self.deck_failed.insert(id);
                return Ok(false);
            }
            if self.spawn_vhid_attach(id, rubylight_vgamepad_proto::vhid_pad::PadKind::SteamDeck) {
                return Ok(false);
            }
            self.deck_failed.insert(id);
            return Ok(false);
        }
        #[cfg(test)]
        if let Some(hook) = &self.test_attach_hook {
            let hook = std::sync::Arc::clone(hook);
            if let Err(error) = self.spawn_attach(AttachKind::Deck, id, move |_cancel| {
                AttachOutcome::Deck(
                    hook(AttachKind::Deck, id)
                        .and_then(|()| anyhow::bail!("simulated Deck attach hook")),
                )
            }) {
                self.warnings.set("input_steam_deck", format!("Steam Deck controller unavailable ({error:#}); the Deck's controls arrive as a virtual pad."));
                self.deck_failed.insert(id);
            }
            return Ok(false);
        }
        let Some(driver) = UsbipDriver::find() else {
            if mode == DeckPad::SteamDeck {
                #[cfg(windows)]
                self.warnings.set("input_steam_deck", "Steam Deck controller unavailable: usbip-win2 is not installed, so the Deck's controls arrive as a virtual pad. Install usbip-win2 on the host to pass the Deck through as a Steam Deck, then reconnect.");
                #[cfg(target_os = "linux")]
                self.warnings.set(
                    "input_steam_deck",
                    deck_issue(&anyhow::anyhow!(USB_MISSING)),
                );
            }
            self.deck_failed.insert(id);
            return Ok(false);
        };
        if let Err(error) = self.spawn_attach(AttachKind::Deck, id, move |cancel| {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return AttachOutcome::Deck(Err(anyhow::anyhow!(
                    "Steam Deck USB attachment cancelled"
                )));
            }
            if mode == DeckPad::Auto && !crate::steam::is_running() {
                return AttachOutcome::SteamNotRunning;
            }
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return AttachOutcome::Deck(Err(anyhow::anyhow!(
                    "Steam Deck USB attachment cancelled"
                )));
            }
            AttachOutcome::Deck(Slot::reserve().and_then(|slot| UsbDeck::plug(driver, slot)))
        }) {
            self.warnings.set("input_steam_deck", deck_issue(&error));
            self.deck_failed.insert(id);
        }
        Ok(false)
    }
    /// Attaches a Switch 2 Pro Controller over usbip-win2 for a client's
    /// Switch 2 Pro Controller, or for every controller when `gamepad =
    /// usbip_switch2` chose it. Returns whether controller `id` is one.
    pub(super) fn ensure_switch2(&mut self, id: u16) -> Result<bool> {
        use butterpollo_input_policy::input_policy::{USBIP_SWITCH2, wants_switch2};
        if self.switch2s.contains_key(&id) {
            return Ok(true);
        }
        if !wants_switch2(self.profile, self.identities.get(&id).copied()) {
            return Ok(false);
        }
        let forced = self.profile == USBIP_SWITCH2;
        if self.switch2_failed.contains(&id) {
            if forced {
                bail!(
                    "Switch 2 Pro Controller USB attachment failed; reconnect after checking {USB_DRIVER}"
                );
            }
            return Ok(false);
        }
        if self.attaching.contains_key(&(AttachKind::Switch2, id)) {
            return Ok(forced);
        }
        // Switch 2 Pro takes precedence over any Deck/DualSense/VHID pad or
        // in-flight attach on the same slot so two virtual pads never coexist.
        self.cancel_attach(AttachKind::Deck, id);
        self.cancel_attach(AttachKind::DualSense, id);
        self.cancel_attach(AttachKind::Vhid, id);
        if let Some(pad) = self.decks.remove(&id) {
            self.detach_usb_pad(id, pad);
        }
        if let Some(pad) = self.dualsenses.remove(&id) {
            self.detach_dualsense(id, pad);
        }
        if let Some(pad) = self.vhid_pads.remove(&id) {
            self.detach_usb_pad(id, pad);
        }
        self.wait_detach_before_plug(id);
        #[cfg(test)]
        if let Some(hook) = &self.test_attach_hook {
            let hook = std::sync::Arc::clone(hook);
            if let Err(error) = self.spawn_attach(AttachKind::Switch2, id, move |_cancel| {
                AttachOutcome::Switch2(
                    hook(AttachKind::Switch2, id)
                        .and_then(|()| anyhow::bail!("simulated Switch2 attach hook")),
                )
            }) {
                self.switch2_failed.insert(id);
                if forced {
                    return Err(error);
                }
            }
            return Ok(forced);
        }
        let Some(driver) = UsbipDriver::find() else {
            let error = anyhow::anyhow!(USB_MISSING);
            self.switch2_failed.insert(id);
            tracing::warn!(
                controller = id,
                error = format!("{error:#}"),
                "Switch 2 Pro Controller attachment failed"
            );
            self.warnings
                .set("input_switch2", switch_issue(&error, forced));
            if forced {
                return Err(error);
            }
            return Ok(false);
        };
        if let Err(error) = self.spawn_attach(AttachKind::Switch2, id, move |cancel| {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return AttachOutcome::Switch2(Err(anyhow::anyhow!(
                    "Switch 2 Pro Controller USB attachment cancelled"
                )));
            }
            AttachOutcome::Switch2(Slot::reserve().and_then(|slot| UsbSwitch2::plug(driver, slot)))
        }) {
            self.switch2_failed.insert(id);
            if forced {
                return Err(error);
            }
        }
        Ok(forced)
    }
    /// Whether Steam was running when controller `id` connected, for the policy's choice of
    /// pad. Asked once per connection, and only under Automatic on a driver that has the Steam
    /// Controller profile, for either a physical Steam Controller (2026) or on-screen Steam
    /// Controller controls in an app started through Steam, so the host's processes are not
    /// listed for every pad.
    fn steam_at_arrival(&mut self, id: u16, kind: u8, capabilities: u16) -> bool {
        use butterpollo_input_policy::input_policy::{
            is_physical_steam_controller, steam_controls,
        };
        let physical =
            is_physical_steam_controller(kind, capabilities, self.identities.get(&id).copied());
        let osc = self.policy.steam_app && steam_controls(kind, capabilities);
        if self.profile != 0
            || self.available & (1 << (VHF_STEAM_CONTROLLER - 1)) == 0
            || (!physical && !osc)
        {
            return false;
        }
        let running = self.steam_running;
        *self.steam_at_arrival.entry(id).or_insert_with(running)
    }
    /// Once controller `id`'s arrival has its pad (`profile`; a USB/IP DualSense counts as the
    /// DualSense): warns when a physical Steam Controller (2026), or on-screen Steam Controller
    /// controls in an app started through Steam, got another pad than the Steam Controller, and
    /// clears the warning once no controller is left so. Logs why, once per arrival.
    pub(super) fn note_steam_controls(
        &mut self,
        id: u16,
        kind: u8,
        capabilities: u16,
        profile: u16,
    ) {
        let identity = self.identities.get(&id).copied();
        let fallback = steam_controller_fallback(
            self.profile,
            kind,
            capabilities,
            identity,
            self.policy.steam_app,
            self.available,
            profile,
        );
        if let Some(warning) = fallback {
            let physical = butterpollo_input_policy::input_policy::is_physical_steam_controller(
                kind,
                capabilities,
                identity,
            );
            tracing::info!(
                controller = id,
                physical_steam_controller = physical,
                driver_has_steam_controller =
                    self.available & (1 << (VHF_STEAM_CONTROLLER - 1)) != 0,
                // Asked only when the driver has the Steam Controller.
                steam_running = ?self.steam_at_arrival.get(&id),
                profile = profile_name(profile),
                "Steam Controller fell back to another virtual pad"
            );
            if self.policy.mice_left_out {
                self.forget_steam_fallback(id);
                mouse_removal::warn(&self.warnings);
                return;
            }
            self.steam_fallbacks.insert(id);
            self.warnings.set("input_steam_controls", warning);
            return;
        }
        if self.profile == 0
            && !self.policy.steam_app
            && butterpollo_input_policy::input_policy::steam_controls(kind, capabilities)
        {
            tracing::info!(
                controller = id,
                profile = profile_name(profile),
                "on-screen Steam Controller controls get no Steam Controller: the stream's app does not start through Steam"
            );
        }
        self.forget_steam_fallback(id);
    }
    /// Controller `id` no longer has on-screen Steam Controller controls without their pad.
    pub(super) fn forget_steam_fallback(&mut self, id: u16) {
        if self.steam_fallbacks.remove(&id) && self.steam_fallbacks.is_empty() {
            self.warnings.clear("input_steam_controls");
        }
    }
    /// The controllers whose pad is a Steam Controller or virtual Steam Deck, a bit each:
    /// their back grips are the pad's own, whether `gamepad` or Automatic chose it.
    pub(in crate::input) fn steam_pads(&self) -> u16 {
        self.profiles
            .iter()
            .filter(|(_, profile)| **profile == VHF_STEAM_CONTROLLER)
            .map(|(&id, _)| id)
            .chain(self.decks.keys().copied())
            .chain(
                self.vhid_pads
                    .iter()
                    .filter(|(_, pad)| {
                        pad.kind() == rubylight_vgamepad_proto::vhid_pad::PadKind::SteamDeck
                    })
                    .map(|(&id, _)| id),
            )
            .filter(|id| *id < 16)
            .fold(0, |mask, id| mask | (1 << id))
    }
    /// Controller slots with an attached Xbox One or Series pad, including under Automatic,
    /// or with the pad that works without focus: SDL 2 leaves XInput alone while its Raw Input
    /// driver runs, and that pad has nothing else to be found by.
    pub(in crate::input) fn vhf_xbox_pads(&self) -> u16 {
        use butterpollo_input_policy::input_policy::{VHF_XBOX_ONE, VHF_XBOX_SERIES, XINPUT_X360};
        self.profiles
            .iter()
            .filter(|(id, profile)| {
                **id < 16 && matches!(**profile, VHF_XBOX_ONE | VHF_XBOX_SERIES | XINPUT_X360)
            })
            .fold(0, |mask, (&id, _)| mask | (1 << id))
    }
    /// Controllers whose pad games can't see yet: Windows still starts its device, or could not,
    /// or it is a type only USB/IP has, which has no other pad until it is attached.
    pub(in crate::input) fn unstarted(&self) -> u16 {
        let starting = self
            .active
            .iter()
            .filter(|(_, slot)| !self.backend.started(u32::from(**slot)))
            .map(|(&id, _)| id);
        let none = self.arrivals.keys().copied();
        starting
            .chain(none.filter(|&id| !self.has_any_pad(id)))
            .filter(|&id| id < 16)
            .fold(0, |mask, id| mask | (1 << id))
    }
    /// Controllers left without a pad because theirs could not be attached.
    pub(in crate::input) fn failed(&self) -> u16 {
        self.switch2_failed
            .union(&self.dualsense_failed)
            .filter(|&&id| id < 16 && !self.has_any_pad(id))
            .fold(0, |mask, &id| mask | (1 << id))
    }
    pub(in crate::input) fn start_failure(&self) -> Option<(Instant, String)> {
        self.backend.start_failure()
    }
    pub(super) fn ensure(&mut self, id: u16) -> Result<()> {
        self.ensure_inner(id, false)
    }

    /// Like [`Self::ensure`], but when an already-plugged VHF pad is replaced with a different
    /// profile (for example a Joy-Con combining/uncombining), immediately seeds the replacement
    /// pad with any currently held controller state so held buttons and sticks are not lost.
    pub(super) fn ensure_and_seed(&mut self, id: u16) -> Result<()> {
        self.ensure_inner(id, true)
    }

    /// The pad controller `id` gets when the policy chose `profile`: a DualShock 4 for an Xbox
    /// pad past Windows' four XInput players, unless its player or its game chose the type.
    /// The pad that works without focus is refused there: only XInput games see it, and it has
    /// no stand-in.
    #[cfg(windows)]
    fn within_xinput(&mut self, id: u16, profile: u16) -> Result<u16> {
        let xbox = xinput_players::is_xbox(profile);
        let stand_in = xinput_players::stand_in(self.available)
            .filter(|_| xbox && self.policy.stand_in_past_xinput);
        if let Some(stand_in) = stand_in {
            if self.xinput_players.contains_key(&id) {
                return Ok(profile);
            }
            if !self.past_xinput.contains(&id) {
                if let Some(player) = self.xinput.take_free() {
                    self.xinput_players.insert(id, player);
                    return Ok(profile);
                }
                self.past_xinput.insert(id);
                self.tell_past_xinput();
            }
            return Ok(stand_in);
        }
        if !xinput_players::takes_player(profile) {
            self.xinput_players.remove(&id);
        } else if !self.xinput_players.contains_key(&id) {
            let player = if xbox {
                self.xinput.take()
            } else {
                self.xinput
                    .take_free()
                    .context(xinput_players::XINPUT_FULL)?
            };
            self.xinput_players.insert(id, player);
        }
        if self.past_xinput.remove(&id) {
            self.tell_past_xinput();
        }
        Ok(profile)
    }
    /// The pad controller `id` gets where `instead` should stand in for `wanted`: that one only
    /// with a place in XInput, which background games take too. Without a place the controller
    /// keeps the pad it has, and one that just arrived gets what a fifth Xbox controller does.
    #[cfg(windows)]
    fn with_place(&mut self, id: u16, wanted: u16, instead: u16) -> u16 {
        use gamepad_backend::Hold;
        let has = (self.active.get(&id)).and_then(|_| self.profiles.get(&id).copied());
        if has == Some(instead) {
            return instead;
        }
        match (self.backend.hold_xinput(), has) {
            // Resting without a pad: the plug says why.
            (Hold::Held, _) | (Hold::Resting, None) => return instead,
            (_, Some(has)) => return has,
            (Hold::Full, None) => {}
        }
        let stand_in =
            xinput_players::stand_in(self.available).filter(|_| self.policy.stand_in_past_xinput);
        let Some(stand_in) = stand_in else {
            return wanted;
        };
        self.xinput_players.remove(&id);
        self.past_xinput.insert(id);
        self.tell_past_xinput();
        stand_in
    }
    /// Says which controllers play as a DualShock 4 because XInput was full.
    pub(super) fn tell_past_xinput(&self) {
        match xinput_players::stand_in_text(&self.past_xinput) {
            Some(text) => self.warnings.set("input_xinput_full", text),
            None => self.warnings.clear("input_xinput_full"),
        }
    }

    fn ensure_inner(&mut self, id: u16, seed_replaced: bool) -> Result<()> {
        if id >= 16 {
            bail!("controller ID out of range");
        }
        self.wait_detach_before_plug(id);
        // The sign-in screen's touch keyboard starts with the first controller. Once, not while
        // there is no pad in `active`: one attached over USB/IP never is, nor one that failed,
        // and every input comes through here.
        #[cfg(windows)]
        if !std::mem::replace(&mut self.sign_in_asked, true) {
            let limit = crate::input::keyboard_scale::limit();
            crate::input::lock_curtain::raise_sign_in_before_plug();
            if crate::input::lock_curtain::sign_in_matters() {
                // One already running at another scale would serve this stream instead; once it is
                // gone, Windows starts a fresh one with this controller.
                let replaced = self
                    .only_ours()
                    .then(|| crate::input::keyboard_scale::replace_stale_keyboard(limit))
                    .flatten();
                // It takes its scale from the primary display, which may still be moving to the
                // stream.
                crate::input::keyboard_scale::wait_before_plug(limit);
                // One this controller starts with something else in front is replaced once the
                // sign-in screen is.
                crate::input::keyboard_scale::note_first_plug();
                if let Some(replaced) = replaced {
                    crate::input::keyboard_scale::report_fresh_keyboard(replaced);
                }
            }
        }
        if self.vhid_pads.contains_key(&id) {
            return Ok(());
        }
        if self.ensure_dualsense(id)? {
            return Ok(());
        }
        let (kind, capabilities) = self.arrivals.get(&id).copied().unwrap_or_default();
        let steam = self.steam_at_arrival(id, kind, capabilities);
        let profile = self
            .policy
            .controller_profile_for(
                self.profile,
                kind,
                capabilities,
                self.identities.get(&id).copied(),
                self.available,
                steam,
            )
            .ok_or_else(|| anyhow::anyhow!("gamepad driver has no supported controller profile"))?;
        #[cfg(windows)]
        let wanted = self.within_xinput(id, profile)?;
        // Counted as the Xbox pad it stands for, so a fifth is a DualShock 4 here too.
        #[cfg(windows)]
        let instead = butterpollo_input_policy::unseen_pads::seen_instead(
            wanted,
            self.available,
            self.sight.no_xbox_driver,
            self.profile != 0,
            self.policy.xinput_instead,
        );
        #[cfg(windows)]
        let profile = match instead {
            Some(instead) => self.with_place(id, wanted, instead),
            None => wanted,
        };
        #[cfg(windows)]
        let was = self.sight.why(id);
        let mut replaced = false;
        if let Some(global) = self.active.get(&id).copied() {
            if self.profiles.get(&id) == Some(&profile) {
                return Ok(());
            }
            replaced = true;
            // Some clients send arrival capabilities after their first state.
            self.backend.unplug(u32::from(global))?;
            self.unlist_pad(id, global);
        }
        if let Some(error) = reclaim_until_lost(&SLOTS, |global| self.backend.unplug(global)) {
            return Err(error);
        }
        // XInput refuses the pad that works without focus in every slot alike.
        let every_slot = profile != XINPUT_X360 && self.backend.every_slot_differs();
        let plugged = plug_in_free_slot(&SLOTS, every_slot, |global| {
            self.backend.plug(u32::from(global), profile)
        });
        // The driver's own reason, not slot exhaustion, when it refused.
        let global = match plugged {
            Ok(Some(global)) => global,
            Ok(None) => bail!("no free virtual controller slots"),
            Err(error) => {
                return Err(error.context(format!(
                    "the gamepad driver could not plug a {} controller",
                    profile_name(profile)
                )));
            }
        };
        self.active.insert(id, global);
        self.profiles.insert(id, profile);
        #[cfg(windows)]
        self.sight.plugged(
            id,
            (global, profile),
            // Neither what the player pressed for nor a fifth's DualShock 4.
            profile == XINPUT_X360 && instead.is_some() && !self.policy.xinput_instead,
            was,
            Instant::now(),
            &self.warnings,
        );
        if let Some(warning) = switch_fallback(self.profile, kind, capabilities, profile) {
            self.warnings.set("input_switch", warning);
        }
        tracing::info!(
            controller = id,
            client_type = kind,
            capabilities = format!("{capabilities:#x}"),
            waveform = capabilities & butterpollo_input_policy::haptics::CAPABILITY != 0,
            backend = self.backend.name(),
            profile = profile_name(profile),
            "virtual controller connected"
        );
        if profile == VHF_STEAM_CONTROLLER {
            tracing::warn!(
                controller = id,
                "virtual Steam Controller connected: never start a controller firmware update from Steam while streaming, it would target the virtual controller, not the real one"
            );
            self.send_steam_attributes(id);
        }
        self.restore_battery(id);
        if seed_replaced && submit::streams_ps_reports(profile) {
            // Arrival may precede the first state indefinitely. A state event
            // itself uses ensure() and submits its controls immediately.
            self.seed_ps(id);
        } else if replaced
            && seed_replaced
            && let Some(Event::Controller {
                buttons,
                left_trigger,
                right_trigger,
                sticks,
                ..
            }) = self.initial_vhf_state(id)
        {
            self.submit_state(id, buttons, left_trigger, right_trigger, &sticks)?;
        }
        Ok(())
    }
    /// Hands the client's real firmware attributes to its virtual Steam
    /// Controller, so Steam judges the real firmware, not the driver's
    /// captured defaults. A client without a real one gets a firmware build
    /// time Steam does not offer to update, since no update can reach a
    /// virtual controller. A driver that predates the request keeps its defaults.
    pub(super) fn send_steam_attributes(&mut self, id: u16) {
        let Some(global) = self.active.get(&id).copied() else {
            return;
        };
        if self.profiles.get(&id) != Some(&VHF_STEAM_CONTROLLER) {
            return;
        }
        let real = self
            .steam_attributes
            .get(&id)
            .copied()
            .filter(|a| a.valid_mask != 0);
        let attributes = real.unwrap_or_else(|| steam_pad::virtual_attributes(id as u8));
        match self
            .backend
            .steam_attributes(u32::from(global), &attributes)
        {
            Ok(()) => tracing::info!(
                controller = id,
                firmware_build_time = format!("{:#x}", attributes.firmware_build_time),
                bootloader_build_time = format!("{:#x}", attributes.bootloader_build_time),
                board_revision = attributes.board_revision,
                fields = format!("{:#x}", attributes.valid_mask),
                transport = attributes.transport,
                source = if real.is_some() {
                    "the client's controller"
                } else {
                    "the host: no real Steam Controller, so Steam offers no firmware update"
                },
                "virtual Steam Controller firmware attributes set"
            ),
            Err(error) if gamepad_backend::answered(&error, DriverStatus::NotSupported) => {
                if !std::mem::replace(&mut self.steam_attributes_unsupported, true) {
                    tracing::info!(
                        controller = id,
                        "the installed gamepad driver predates Steam Controller attributes; the virtual controller keeps its defaults"
                    );
                }
            }
            Err(error) => {
                self.lost |= gamepad_backend::driver_lost(&error);
                tracing::warn!(
                    controller = id,
                    error = format!("{error:#}"),
                    "the gamepad driver refused the Steam Controller's attributes"
                );
            }
        }
    }
    fn ensure_dualsense(&mut self, id: u16) -> Result<bool> {
        use butterpollo_input_policy::{
            input_policy::{USBIP_DUALSENSE, VHF_DUALSENSE},
            ps_speaker::wants_usb_dualsense,
        };
        if self.dualsenses.contains_key(&id)
            || self
                .vhid_pads
                .get(&id)
                .is_some_and(|p| p.kind().is_dualsense_family())
        {
            return Ok(true);
        }
        if self.switch2s.contains_key(&id)
            || self.decks.contains_key(&id)
            || self.vhid_pads.contains_key(&id)
            || self.attaching.contains_key(&(AttachKind::Switch2, id))
            || self.attaching.contains_key(&(AttachKind::Deck, id))
        {
            return Ok(false);
        }
        let forced = self.profile == USBIP_DUALSENSE;
        if self.dualsense_failed.contains(&id) {
            if forced {
                bail!("DualSense USB attachment failed; reconnect after checking {USB_DRIVER}");
            }
            return Ok(false);
        }
        let (kind, caps) = self.arrivals.get(&id).copied().unwrap_or_default();
        let steam = self.steam_at_arrival(id, kind, caps);
        let selected = self.policy.controller_profile_for(
            self.profile,
            kind,
            caps,
            self.identities.get(&id).copied(),
            self.available,
            steam,
        );
        // No silent switch: existing VHF DualSense and usbip-win2 players stay on their
        // current driver. Only when explicitly opted in (`native_hid_pads = true`), usbip-win2
        // is absent, and rubylight_vhid is staged, spawn an async rubylight_vhid attach while
        // keeping the temporary VHF pad responsive until completion.
        if !forced
            && self.profile == 0
            && self.policy.native_hid_pads
            && selected == Some(VHF_DUALSENSE)
            && !self.usbip_present()
            && self.vhid_opener.is_some()
            && !self.vhid_failed.contains(&id)
        {
            let pad_kind = vhid_pad::dualsense_pad_kind(self.identities.get(&id).copied());
            let _ = self.spawn_vhid_attach(id, pad_kind);
            return Ok(false);
        }
        if !forced && (!wants_usb_dualsense(kind, caps) || selected != Some(VHF_DUALSENSE)) {
            return Ok(false);
        }
        if self.attaching.contains_key(&(AttachKind::DualSense, id)) {
            return Ok(forced);
        }
        #[cfg(test)]
        if let Some(hook) = &self.test_attach_hook {
            let hook = std::sync::Arc::clone(hook);
            if let Err(error) = self.spawn_attach(AttachKind::DualSense, id, move |_cancel| {
                AttachOutcome::DualSense(
                    hook(AttachKind::DualSense, id)
                        .and_then(|()| anyhow::bail!("simulated DualSense attach hook")),
                )
            }) {
                self.dualsense_failed.insert(id);
                if forced {
                    return Err(error);
                }
            }
            return Ok(forced);
        }
        let Some(driver) = UsbipDriver::find() else {
            let error = anyhow::anyhow!(USB_MISSING);
            self.dualsense_failed.insert(id);
            self.warnings
                .set("input_dualsense", dualsense_issue(&error, forced));
            if forced {
                return Err(error);
            }
            return Ok(false);
        };
        let audio_wake = self.wake.clone();
        if let Err(error) =
            self.spawn_attach(AttachKind::DualSense, id, move |cancel| {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return AttachOutcome::DualSense(Err(anyhow::anyhow!(
                        "DualSense USB attachment cancelled"
                    )));
                }
                AttachOutcome::DualSense(Slot::reserve().and_then(|slot| {
                    UsbDualSense::plug(driver, slot, id, caps, audio_wake, &cancel)
                }))
            })
        {
            self.dualsense_failed.insert(id);
            if forced {
                return Err(error);
            }
        }
        Ok(forced)
    }
}

pub(super) fn profile_name(profile: u16) -> &'static str {
    match profile {
        butterpollo_input_policy::input_policy::VIGEM_X360 => "vigem_x360",
        butterpollo_input_policy::input_policy::XINPUT_X360 => "xinput_x360",
        VIGEM_DS4 => "vigem_ds4",
        3 => "vhf_xbox_one",
        4 => "vhf_xbox",
        5 => "vhf_ds4",
        6 => "vhf_ds5",
        7 => "vhf_switch",
        butterpollo_input_policy::input_policy::VHF_SWITCH_JOYCON_LEFT => "vhf_joycon_left",
        butterpollo_input_policy::input_policy::VHF_SWITCH_JOYCON_RIGHT => "vhf_joycon_right",
        VHF_STEAM_CONTROLLER => "vhf_steam",
        butterpollo_input_policy::input_policy::USBIP_SWITCH2 => "usbip_switch2",
        _ => "vhf",
    }
}

/// The session warning for a Nintendo controller (Moonlight type 3) that automatic
/// selection made another pad because the driver has no Switch Pro profile.
pub(super) fn switch_fallback(
    configured: u16,
    kind: u8,
    capabilities: u16,
    profile: u16,
) -> Option<String> {
    use butterpollo_input_policy::input_policy::{
        VHF_DS4, VHF_DUALSENSE, VHF_SWITCH, VHF_SWITCH_JOYCON_LEFT, VHF_SWITCH_JOYCON_RIGHT,
    };
    if configured != 0
        || kind != 3
        || matches!(
            profile,
            VHF_SWITCH | VHF_SWITCH_JOYCON_LEFT | VHF_SWITCH_JOYCON_RIGHT
        )
    {
        return None;
    }
    let pad = match profile {
        VHF_DUALSENSE => "a DualSense",
        VHF_DS4 => "a DualShock 4",
        _ => "an Xbox controller",
    };
    let gyro = if capabilities & 0x30 == 0 {
        ""
    } else if matches!(profile, VHF_DUALSENSE | VHF_DS4) {
        ", which keeps its gyro"
    } else {
        ", without its gyro"
    };
    Some(format!(
        "The gamepad driver has no Switch Pro profile, so the Nintendo controller plays as {pad}{gyro}. {HID_HELP}"
    ))
}

/// The session warning for a physical Steam Controller (2026), or a controller carrying
/// on-screen Steam Controller controls in an app started through Steam (`steam_app`), that
/// automatic selection gave another pad (`profile`): the driver has no Steam Controller, or
/// Steam was not running when the controller connected.
pub(super) fn steam_controller_fallback(
    configured: u16,
    kind: u8,
    capabilities: u16,
    identity: Option<(u16, u16)>,
    steam_app: bool,
    available: u32,
    profile: u16,
) -> Option<String> {
    use butterpollo_input_policy::input_policy::{
        VHF_DS4, VHF_DUALSENSE, is_physical_steam_controller, steam_controls,
    };
    let physical = is_physical_steam_controller(kind, capabilities, identity);
    let osc = steam_app && steam_controls(kind, capabilities);
    if configured != 0 || profile == VHF_STEAM_CONTROLLER || (!physical && !osc) {
        return None;
    }
    let pad = match profile {
        VHF_DUALSENSE => "a DualSense, which has a touchpad but no back buttons or grips",
        VHF_DS4 => "a DualShock 4, which has a touchpad but no back buttons or grips",
        _ => "an Xbox controller, on which the trackpads, back buttons and grip touch do nothing",
    };
    let subject = if physical {
        "the Steam Controller"
    } else {
        "the controller with the on-screen Steam Controller controls"
    };
    Some(if available & (1 << (VHF_STEAM_CONTROLLER - 1)) == 0 {
        format!(
            "Steam Controller unavailable: the gamepad driver has no Steam Controller profile, so {subject} plays as {pad}. {HID_HELP}"
        )
    } else {
        format!(
            "Steam Controller unavailable: Steam was not running when {subject} connected, so it plays as {pad}. Start Steam, then reconnect."
        )
    })
}

#[cfg(test)]
pub(super) fn steam_controls_fallback(
    configured: u16,
    kind: u8,
    capabilities: u16,
    steam_app: bool,
    available: u32,
    profile: u16,
) -> Option<String> {
    steam_controller_fallback(
        configured,
        kind,
        capabilities,
        None,
        steam_app,
        available,
        profile,
    )
}
