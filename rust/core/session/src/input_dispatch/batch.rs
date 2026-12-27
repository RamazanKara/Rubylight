//! Input event batching, staging, and per-event dispatch for [`Dispatch`].

use super::*;

impl<T: Target> Dispatch<T> {
    pub fn apply(&mut self, e: &Event) -> Result<()> {
        let mut errors = self.apply_all(std::slice::from_ref(e));
        errors.pop().map_or(Ok(()), Err)
    }
    /// Apply a pass of events in order, with one native call where the
    /// order allows; returns why events failed.
    pub fn apply_all(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        if tracing::enabled!(target: "input_timing", tracing::Level::TRACE) {
            for e in events {
                if let Event::Relative { x, y } = e {
                    tracing::trace!(
                        target: "input_timing",
                        qpc = T::qpc(),
                        x,
                        y,
                        "arrived"
                    );
                }
            }
        }
        // Fast path: if every event in this pass is a gamepad/motion/battery/arrival event,
        // submit them in one batch without taking the global keyboard/mouse `SEND_ORDER` mutex.
        if !events.is_empty() && events.iter().all(is_gamepad_event) {
            self.pending.pad_batch.clear();
            for e in events {
                if !self.policy.allows(e) {
                    continue;
                }
                if let Event::Haptics(enabled) = *e {
                    self.haptics = enabled;
                    if let Some(gamepads) = &self.gamepads {
                        gamepads.set_haptics(enabled);
                    }
                } else {
                    self.pending.pad_batch.push(e.clone());
                }
            }
            self.flush_pad_batch();
            return std::mem::take(&mut self.pending.errors);
        }
        self.pending.pad_batch.clear();
        // Initialize the gamepad thread outside `SEND_ORDER` when a configured
        // `guide_button_hotkey` triggers so lazy thread/device setup never stalls
        // global keyboard/mouse dispatch.
        self.ensure_gamepads_for_guide(events);
        let order = SEND_ORDER.lock().unwrap();
        for e in events {
            if is_gamepad_event(e) && !matches!(e, Event::Haptics(_)) {
                if self.policy.allows(e) {
                    self.pending.pad_batch.push(e.clone());
                }
                continue;
            }
            if let Err(error) = self.stage(e, &order) {
                self.pending.errors.push(error);
            }
        }
        if let Err(error) = self.0.flush_touch_moves() {
            self.pending.errors.push(error);
        }
        self.flush_and_sync_locked(&order);
        drop(order);
        self.tell_clicks();
        self.flush_pad_batch();
        std::mem::take(&mut self.pending.errors)
    }
    /// Pre-initializes `self.gamepads` outside `SEND_ORDER` when `events` will press
    /// `guide_button_hotkey`.
    pub(super) fn ensure_gamepads_for_guide(&mut self, events: &[Event]) {
        if self.gamepads.is_some() || !self.policy.controller || !self.client_controller_allowed {
            return;
        }
        let Some(binding) = self.policy.guide_button_hotkey else {
            return;
        };
        let mut preview = self.guide_hotkey;
        let will_press = events.iter().any(|e| {
            self.policy.allows(e)
                && matches!(
                    e,
                    Event::Keyboard {
                        key,
                        down,
                        modifiers,
                        ..
                    } if preview.on_key(Some(binding), *key, *modifiers, *down)
                        == butterpollo_input_policy::guide_hotkey::GuideAction::PressGuide
                )
        });
        if will_press {
            let _ = self.gamepads();
        }
    }
    /// Drains the pass's scratch gamepad batch into the gamepad worker, preserving its
    /// backing allocation for subsequent passes.
    fn flush_pad_batch(&mut self) {
        if self.pending.pad_batch.is_empty() {
            return;
        }
        if self.gamepads.is_none()
            && let Err(error) = self.gamepads()
        {
            self.pending.pad_batch.clear();
            self.pending.errors.push(error.into());
            return;
        }
        let state = self.0.state_mut();
        if let Some(gamepads) = &state.gamepads {
            gamepads.send_batch(&mut state.pending.pad_batch);
        }
    }
    /// Add an event's keyboard and mouse input to the pass, or apply it.
    pub(super) fn stage(&mut self, e: &Event, order: &std::sync::MutexGuard<'_, ()>) -> Result<()> {
        if !self.policy.allows(e) {
            return Ok(());
        }
        use Event::*;
        // Touch moves held back go out before anything that follows them.
        if !matches!(e, Touch { event: 3, .. })
            && let Err(error) = self.0.flush_touch_moves()
        {
            self.pending.errors.push(error);
        }
        if let Touch {
            event, id, x, y, ..
        } = *e
            && self.policy.touch.translates()
        {
            // Relative movement and scrolling are measured in stream pixels; the stream sets
            // its size before input, so 1080p stands in only for a touch that comes earlier.
            // Under a host resolution cap those are the coded picture's pixels, not the
            // larger display's, so tap slop and scroll distance feel slightly finer (absolute
            // positions still map onto the whole display).
            let size = self.0.stream().or_else(|| self.0.rect()?.size());
            let state = self.0.state_mut();
            let inputs = state.touch_profile.translate(
                &state.policy.touch,
                event,
                id,
                [x, y],
                size.unwrap_or((1920, 1080)),
                std::time::Instant::now(),
            );
            for input in &inputs {
                if let Err(error) = self.stage(input, order) {
                    self.pending.errors.push(error);
                }
            }
            return Ok(());
        }
        match e {
            // How a key or button is sent depends on the keys or buttons held,
            // including those pressed earlier in the pass.
            Keyboard {
                key,
                down,
                modifiers,
                ..
            } => {
                if self.press_pending(true) {
                    self.flush_and_sync_locked(order);
                }
                if *down && !self.deferred_key_releases.is_empty() {
                    let target = mapped_keyboard_identity(&self.policy, *key, *modifiers);
                    self.flush_deferred_keys_for_down_locked(order, target);
                }
            }
            MouseButton { button, down } => {
                if *button == 1 {
                    self.pending.clicks.push(*down);
                }
                if self.press_pending(false) {
                    self.flush_and_sync_locked(order);
                }
                if *down && !self.deferred_key_releases.is_empty() {
                    self.flush_deferred_modifiers_locked(order);
                }
            }
            // Finish the absolute-mode click before relative input can press again.
            Relative { .. } if self.left_release.is_some() => {
                self.flush_and_sync_locked(order);
                if let Err(error) = self.release_deferred_left_locked(order, false) {
                    self.pending.errors.push(error);
                }
            }
            Text(_) if !self.deferred_key_releases.is_empty() => {
                self.flush_deferred_modifiers_locked(order);
            }
            // Touch and pen go through another call: keep them in order.
            Touch { .. } | Pen { .. } => {
                self.flush_and_sync_locked(order);
                if !self.deferred_key_releases.is_empty() {
                    self.flush_deferred_modifiers_locked(order);
                }
            }
            _ => {}
        }
        let start = self.pending.inputs.len();
        let press = self.stage_event(e)?;
        let end = self.pending.inputs.len();
        if end > start {
            let staged = match (press, e) {
                (Some(press), _) => Staged::Press(press),
                (None, Keyboard { down: false, .. } | MouseButton { down: false, .. }) => {
                    Staged::Release
                }
                _ => Staged::Other,
            };
            self.pending.events.push((end, staged));
        } else if let Some(press) = press {
            // Nothing to send, such as a key another client holds.
            self.hold(press);
        }
        Ok(())
    }
    fn stage_event(&mut self, e: &Event) -> Result<Option<Press>> {
        use Event::*;
        match e {
            Relative { x, y } => {
                self.absolute = false;
                self.pending.push_auto(T::record(Record::Relative {
                    x: i32::from(*x),
                    y: i32::from(*y),
                }));
            }
            Absolute {
                x,
                y,
                width,
                height,
            } => {
                self.absolute = true;
                let Some(mapping) = self.0.mapping() else {
                    return Ok(None);
                };
                let (at, motion) = mapping.absolute(*x, *y, *width, *height);
                self.0.moved_to(at[0], at[1]);
                self.pending.push_auto(T::record(motion));
            }
            // A press belongs to the position that was dropped before it.
            MouseButton { down: true, .. } if self.0.resizing() && self.absolute => {
                return Ok(None);
            }
            MouseButton { button, down } => {
                // With absolute input (touch, pen, a tablet), Moonlight sends a
                // right press right after a left release for a long press: the
                // left click would land first and open a link. Hold the left
                // release back briefly while letting any right-button press and
                // release flow through normally so both touch long-press context
                // menus and mouse right-hold/drag/ADS work cleanly.
                if *button == 1 && self.absolute && !self.policy.left_release_delay.is_zero() {
                    if !*down && self.buttons.contains(button) {
                        self.buttons.remove(button);
                        self.left_release_virtual = self.virtual_buttons.remove(button);
                        self.left_release =
                            Some(std::time::Instant::now() + self.policy.left_release_delay);
                        return Ok(None);
                    }
                    if *down && self.left_release.take().is_some() {
                        // Still down in the host: its release never went out.
                        self.buttons.insert(*button);
                        if std::mem::take(&mut self.left_release_virtual) {
                            self.virtual_buttons.insert(*button);
                        }
                        return Ok(None);
                    }
                }
                let owned = self.buttons.contains(button);
                let virtual_route = if *down {
                    !owned && self.0.virtual_mouse_ready()
                } else {
                    owned && self.virtual_buttons.remove(button)
                };
                let held_id = u32::from(*button)
                    | if virtual_route {
                        VIRTUAL_BUTTON_FLAG
                    } else {
                        0
                    };
                let route = if virtual_route {
                    MouseRoute::Virtual
                } else {
                    MouseRoute::Injection
                };
                let pending = &mut self.pending;
                Self::update_held(
                    &mut HELD.lock().unwrap(),
                    (false, held_id),
                    *down,
                    owned,
                    Self::button(*button, *down),
                    |input| {
                        for &item in input {
                            pending.push_routed(item, route);
                        }
                        Ok(())
                    },
                )?;
                if *down {
                    if virtual_route {
                        self.virtual_buttons.insert(*button);
                    }
                    return Ok(Some(Press {
                        keyboard: false,
                        id: held_id,
                        source: 0,
                        flags: 0,
                        counted: !owned,
                        repeat: None,
                        virtual_key: None,
                    }));
                }
                // A release is recorded even when the target refuses it.
                self.buttons.remove(button);
            }
            Scroll { amount, horizontal } => {
                let index = usize::from(*horizontal);
                let amount = if self.policy.high_resolution_scrolling {
                    i32::from(*amount)
                } else {
                    self.scroll[index] += i32::from(*amount);
                    let amount = self.scroll[index] / 120 * 120;
                    self.scroll[index] -= amount;
                    amount
                };
                if amount == 0 {
                    return Ok(None);
                }
                self.pending.push_auto(T::record(Record::Scroll {
                    amount,
                    horizontal: *horizontal,
                }));
            }
            Keyboard {
                key,
                down,
                flags,
                modifiers,
            } => {
                let guide_binding = (self.policy.controller && self.client_controller_allowed)
                    .then_some(self.policy.guide_button_hotkey)
                    .flatten();
                if guide_binding.is_some() || self.guide_hotkey.is_pressed() {
                    use butterpollo_input_policy::guide_hotkey::GuideAction;
                    match self
                        .guide_hotkey
                        .on_key(guide_binding, *key, *modifiers, *down)
                    {
                        GuideAction::PressGuide => {
                            if let Some(pads) = &self.gamepads {
                                pads.set_guide_override(true);
                            }
                            return Ok(None);
                        }
                        GuideAction::ReleaseGuideSwallow => {
                            if let Some(pads) = &self.gamepads {
                                pads.set_guide_override(false);
                            }
                            return Ok(None);
                        }
                        GuideAction::ReleaseGuideAndPass => {
                            if let Some(pads) = &self.gamepads {
                                pads.set_guide_override(false);
                            }
                        }
                        GuideAction::Swallow => return Ok(None),
                        GuideAction::Pass => {}
                    }
                }
                let mut source = keyboard_identity(*key, *modifiers);
                // A client can set the extended-key bit on the press but not
                // on the release: release the key that is held, or it stays
                // down and keeps repeating.
                if !*down
                    && !self.key_sources.contains_key(&source)
                    && self
                        .key_sources
                        .contains_key(&(source ^ EXPLICIT_EXTENDED_KEY))
                {
                    source ^= EXPLICIT_EXTENDED_KEY;
                }
                let key = if *down {
                    if self.key_sources.contains_key(&source) {
                        return Ok(None);
                    }
                    let key = mapped_keyboard_identity(&self.policy, *key, *modifiers);
                    if self.keys.contains(&key) {
                        self.key_sources.insert(source, key);
                        return Ok(None);
                    }
                    key
                } else {
                    let Some(key) = self.key_sources.remove(&source) else {
                        return Ok(None);
                    };
                    // Two client keys may map to one host key. It stays down
                    // until the last source lets go, without restarting repeat.
                    if self.key_sources.values().any(|mapped| *mapped == key) {
                        return Ok(None);
                    }
                    key
                };
                let owned = self.keys.contains(&key);
                let flags = if *down {
                    *flags
                } else {
                    self.key_flags.get(&key).copied().unwrap_or(*flags)
                };
                if !*down
                    && owned
                    && !self.synthetic_tap_hold.is_zero()
                    && let Some(due) = self.deferred_key_release_due(key, Instant::now())
                {
                    self.repeat_released(key);
                    self.deferred_key_releases
                        .push_back(DeferredKeyRelease { key, flags, due });
                    return Ok(None);
                }
                let input = self.key_scan(key, *down, flags);
                let always_send_scancodes = self.policy.always_send_scancodes;
                // HELD is taken once for the whole event: the modifiers to press
                // around the key are decided under it, and the press or release
                // updates it.
                let mut held = HELD.lock().unwrap();
                let modifiers = if *down && !owned {
                    self.synthetic_modifiers(key, *modifiers, &held)
                } else {
                    0
                };
                let pending = &mut self.pending;
                if modifiers == 0 {
                    Self::update_held(&mut held, (true, key), *down, owned, input, |input| {
                        for &item in input {
                            pending.push_auto(item);
                        }
                        Ok(())
                    })?;
                } else {
                    // The client reported a modifier it never pressed as a
                    // key: press it around this key only, as Vibepollo does.
                    // Keep the entire synthetic [ModDown, Target, ModUp] group
                    // on SendInput whenever the wrapped target cannot use VHF HID.
                    let count = held.get(&(true, key)).copied().unwrap_or(0);
                    if count == 0 {
                        let route = if T::key_route(&input).is_some() {
                            MouseRoute::Auto
                        } else {
                            MouseRoute::Injection
                        };
                        Self::with_modifiers(input, modifiers, always_send_scancodes, |items| {
                            for &item in items {
                                pending.push_routed(item, route);
                            }
                        });
                    }
                    held.insert((true, key), count + 1);
                }
                // A press the target refuses is not held; a release is recorded
                // even when the target refuses it, or the key keeps repeating.
                if *down {
                    let virtual_key =
                        T::key_route(&input).filter(|_| self.0.virtual_keyboard_ready());
                    return Ok(Some(Press {
                        keyboard: true,
                        id: key,
                        source,
                        flags,
                        counted: !owned,
                        repeat: (!owned && !is_modifier(key)).then_some(modifiers),
                        virtual_key,
                    }));
                }
                self.keys.remove(&key);
                self.key_flags.remove(&key);
                self.key_pressed_at.remove(&key);
                self.repeat_released(key);
            }
            Text(s) => {
                let mut units = [0u16; 2];
                for ch in s.chars() {
                    let encoded = ch.encode_utf16(&mut units);
                    for &v in encoded.iter() {
                        self.pending.push_auto(Self::key(v, true, true));
                    }
                    for &v in encoded.iter() {
                        self.pending.push_auto(Self::key(v, false, true));
                    }
                }
            }
            Touch { .. } | Pen { .. } | Touchpad { .. } => self.0.pointer_event(e)?,
            Haptics(enabled) => {
                self.haptics = *enabled;
                if let Some(gamepads) = &self.gamepads {
                    gamepads.set_haptics(*enabled);
                }
            }
            // Only the VHF Steam Controller profile takes them.
            Controller { .. }
            | SteamAttributes(_)
            | ControllerIdentity(_)
            | Arrival { .. }
            | ControllerTouch { .. }
            | Motion { .. }
            | Battery { .. } => self.gamepads()?.send(e.clone()),
        }
        Ok(None)
    }
}

fn is_gamepad_event(e: &Event) -> bool {
    matches!(
        e,
        Event::Controller { .. }
            | Event::SteamAttributes(_)
            | Event::ControllerIdentity(_)
            | Event::Arrival { .. }
            | Event::ControllerTouch { .. }
            | Event::Motion { .. }
            | Event::Battery { .. }
            | Event::Haptics(_)
    )
}
