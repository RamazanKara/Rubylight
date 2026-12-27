//! Keyboard and pointer timing, batching, and held-key ownership.

use super::*;

impl<T: Target> Dispatch<T> {
    fn send(&self, inputs: &[T::Native], forced: Option<MouseRoute>) -> Result<()> {
        if let Some(error) = self.0.delivery(inputs, &[], forced).1 {
            bail!(error);
        }
        Ok(())
    }
    /// A mouse release must follow the exact path of its matching press.
    fn send_held(&self, keyboard: bool, id: u32, input: T::Native) -> Result<()> {
        let route = if keyboard {
            None
        } else if id & VIRTUAL_BUTTON_FLAG != 0 {
            Some(MouseRoute::Virtual)
        } else {
            Some(MouseRoute::Injection)
        };
        self.send(&[input], route)
    }
    /// Record only the keyboard and mouse presses accepted by the host.
    pub(super) fn flush_locked(&mut self, _order: &std::sync::MutexGuard<'_, ()>) {
        if self.pending.inputs.is_empty() {
            return;
        }
        let (sent, refused) = self
            .0
            .delivery(&self.pending.inputs, &self.pending.routes, None);
        let mut events = std::mem::take(&mut self.pending.events);
        for (end, staged) in events.drain(..) {
            if end <= sent {
                if let Staged::Press(press) = staged {
                    self.hold(press);
                }
                continue;
            }
            let mut why = refused.as_deref();
            let own;
            match staged {
                Staged::Press(press) if press.counted => {
                    let mut held = HELD.lock().unwrap();
                    let identity = (press.keyboard, press.id);
                    match held.get(&identity).copied().unwrap_or(0) {
                        0 | 1 => held.remove(&identity),
                        count => held.insert(identity, count - 1),
                    };
                }
                // Held up by the refused input before it and never tried. Nothing remembers
                // the key as held any more, so without this it would stay down for good.
                Staged::Release if end - 1 > sent => {
                    let (input, routes) = (end - 1..end, &self.pending.routes);
                    let route = routes.get(input.clone()).unwrap_or_default();
                    own = self.0.delivery(&self.pending.inputs[input], route, None).1;
                    if own.is_none() {
                        continue;
                    }
                    why = own.as_deref();
                }
                _ => {}
            }
            self.pending.errors.push(anyhow::anyhow!(
                "{}",
                why.unwrap_or("input injection failed")
            ));
        }
        self.pending.events = events;
        self.pending.routes.clear();
        self.pending.inputs.clear();
    }
    /// Record a press accepted by the host.
    pub(super) fn hold(&mut self, press: Press) {
        if !press.keyboard {
            self.buttons.insert(press.id as u8);
            return;
        }
        self.keys.insert(press.id);
        self.key_sources.insert(press.source, press.id);
        self.key_flags.insert(press.id, press.flags);
        self.key_pressed_at
            .insert(press.id, std::time::Instant::now());
        // Keys the VHF virtual keyboard takes get OS-native typematic repeat from
        // kbdhid.sys. One it refused, because its driver just went away, was sent
        // with SendInput and needs software repeat like any other.
        if let Some(modifiers) = press.repeat
            && !press.virtual_key.is_some_and(KeyboardRoute::repeats)
            && let Some(delay) = self.policy.repeat_delay
        {
            // A second held key takes over repeating; the key it displaces
            // stays held underneath and resumes when this one is released
            // instead of repeat stopping for good.
            self.repeat_stack.retain(|(key, ..)| *key != press.id);
            if let Some(active) = self.repeat.take()
                && active.0 != press.id
            {
                self.repeat_stack.push(active);
            }
            self.repeat = Some((
                press.id,
                press.flags,
                modifiers,
                std::time::Instant::now() + delay,
            ));
        }
    }
    /// A held key went away: forget it as a repeater, and when it was the
    /// active one promote the most recently displaced held key, due one
    /// repeat period from now (its own delay elapsed while it waited).
    pub(super) fn repeat_released(&mut self, key: u32) {
        self.repeat_stack.retain(|(held, ..)| *held != key);
        if self.repeat.is_some_and(|(active, ..)| active == key) {
            self.repeat = self.repeat_stack.pop().map(|(key, flags, modifiers, _)| {
                (
                    key,
                    flags,
                    modifiers,
                    std::time::Instant::now() + self.policy.repeat_period,
                )
            });
        }
    }
    /// Whether a key (or button) press of the pass is still unsent: what
    /// recording it changes decides how a later key (or button) is sent.
    pub(super) fn press_pending(&self, keyboard: bool) -> bool {
        self.pending
            .events
            .iter()
            .any(|(_, staged)| matches!(staged, Staged::Press(p) if p.keyboard == keyboard))
    }
    pub(super) fn key(key: u16, down: bool, unicode: bool) -> T::Native {
        T::record(if unicode {
            Record::Unicode { unit: key, down }
        } else {
            Record::virtual_key(key, down)
        })
    }
    pub(super) fn button(button: u8, down: bool) -> T::Native {
        T::record(Record::Button { button, down })
    }
    pub(super) fn key_scan(&self, key: u32, down: bool, flags: u8) -> T::Native {
        Self::keyboard_input(
            key,
            down,
            flags,
            self.policy.always_send_scancodes,
            self.layout.as_ref(),
        )
    }
    pub(super) fn keyboard_input(
        key: u32,
        down: bool,
        flags: u8,
        always_send_scancodes: bool,
        layout: Option<&T::Layout>,
    ) -> T::Native {
        let extended = key & EXPLICIT_EXTENDED_KEY != 0;
        let key = key as u16;
        // Normalized Moonlight VKs always use the fixed US table. Non-normalized
        // keys use the client's layout, falling back to the host only when configured.
        let scan = if key == 0x2c && (flags & 1 == 0 || always_send_scancodes) {
            // Print Screen is E0 37. The legacy SysRq scan 54 fails for newer clients.
            0x37
        } else if flags & 1 == 0 {
            u16::from(SCANCODES[(key & 255) as usize])
        } else if always_send_scancodes && !matches!(key, 0x5b | 0x5c | 0x13) {
            T::scancode(key, layout)
        } else {
            0
        };
        let code = if scan == 0 {
            Key::Virtual(key)
        } else {
            Key::Scan(scan)
        };
        T::record(Record::Key {
            code,
            extended: extended || legacy_extended_key(key),
            down,
        })
    }
    /// Delayed releases and key repeat have their own deadlines; waiting for
    /// the 8 ms feedback tick would make a 10 ms release take up to 18 ms.
    pub fn due(&mut self) -> Result<()> {
        let now = std::time::Instant::now();
        let mut first = None;
        if self.left_release.is_some_and(|due| now >= due)
            && let Err(error) = self.release_deferred_left(false)
        {
            first.get_or_insert(error);
        }
        if let Err(error) = self.release_due_deferred_keys() {
            first.get_or_insert(error);
        }
        if let Some((key, flags, modifiers, due)) = self.repeat
            && now >= due
        {
            self.repeat = Some((key, flags, modifiers, now + self.policy.repeat_period));
            let _order = SEND_ORDER.lock().unwrap();
            let (target, mods, forced) = {
                let held = HELD.lock().unwrap();
                let mods = unheld_modifiers(key, modifiers, &self.keys, &held);
                let target = Self::keyboard_input(
                    key,
                    true,
                    flags,
                    self.policy.always_send_scancodes,
                    self.layout.as_ref(),
                );
                let forced = (mods != 0
                    && !T::key_route(&target).is_some_and(KeyboardRoute::repeats))
                .then_some(MouseRoute::Injection);
                (target, mods, forced)
            };
            let result =
                Self::with_modifiers(target, mods, self.policy.always_send_scancodes, |inputs| {
                    self.send(inputs, forced)
                });
            if let Err(error) = result {
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }
    /// Returns the deferred release deadline when a key-up arrived as a zero-gap
    /// synthetic tap (e.g. Xbox Moonlight's on-screen keyboard sending `KeyDown` + `KeyUp`
    /// back-to-back with 0 ms delay), or a trailing modifier release for an active tap.
    pub(super) fn deferred_key_release_due(&self, key: u32, now: Instant) -> Option<Instant> {
        if is_modifier(key) {
            if self
                .deferred_key_releases
                .iter()
                .any(|entry| !is_modifier(entry.key))
            {
                // Anchor trailing modifiers to the latest pending deadline so an out-of-order
                // earlier tap never releases a wrapped modifier prematurely.
                return self
                    .deferred_key_releases
                    .iter()
                    .map(|entry| entry.due)
                    .max();
            }
            return None;
        }
        let pressed_at = self.key_pressed_at.get(&key).copied()?;
        (now.saturating_duration_since(pressed_at) < SYNTHETIC_TAP_THRESHOLD)
            .then_some(pressed_at + self.synthetic_tap_hold)
    }
    /// Releases all deferred synthetic-tap keys whose hold deadline has elapsed.
    pub(super) fn release_due_deferred_keys(&mut self) -> Result<()> {
        let now = std::time::Instant::now();
        if !self
            .deferred_key_releases
            .iter()
            .any(|entry| now >= entry.due)
        {
            return Ok(());
        }
        let order = SEND_ORDER.lock().unwrap();
        self.flush_and_sync_locked(&order);
        let mut first = None;
        let mut index = 0;
        while index < self.deferred_key_releases.len() {
            if now >= self.deferred_key_releases[index].due {
                let entry = self.deferred_key_releases.remove(index).unwrap();
                if let Err(error) = self.release_deferred_key_locked(&order, entry) {
                    first.get_or_insert(error);
                }
            } else {
                index += 1;
            }
        }
        first.map_or(Ok(()), Err)
    }
    fn flush_deferred_through_locked(&mut self, order: &std::sync::MutexGuard<'_, ()>, pos: usize) {
        // Drain any already-staged inputs (moves, non-deferred releases) before emitting
        // deferred releases directly via `self.send`.
        self.flush_and_sync_locked(order);
        for _ in 0..=pos {
            let entry = self.deferred_key_releases.pop_front().unwrap();
            if let Err(error) = self.release_deferred_key_locked(order, entry) {
                self.pending.errors.push(error);
            }
        }
    }
    /// Flushes deferred releases in arrival order up through the latest entry required
    /// before injecting a new key-down for `target`: `target` itself (for rapid double-taps)
    /// and any deferred modifier release (so finished Shift/Ctrl/Alt/Win taps never leak).
    pub(super) fn flush_deferred_keys_for_down_locked(
        &mut self,
        order: &std::sync::MutexGuard<'_, ()>,
        target: u32,
    ) {
        let target_pos = self
            .deferred_key_releases
            .iter()
            .position(|entry| entry.key == target);
        let modifier_pos = self
            .deferred_key_releases
            .iter()
            .rposition(|entry| is_modifier(entry.key));
        if let Some(pos) = target_pos.max(modifier_pos) {
            self.flush_deferred_through_locked(order, pos);
        }
    }
    /// Flushes any deferred modifier releases (and preceding wrapped taps) before a
    /// subsequent click, text, touch, or pen event so finished modifier taps never leak.
    pub(super) fn flush_deferred_modifiers_locked(
        &mut self,
        order: &std::sync::MutexGuard<'_, ()>,
    ) {
        if let Some(pos) = self
            .deferred_key_releases
            .iter()
            .rposition(|entry| is_modifier(entry.key))
        {
            self.flush_deferred_through_locked(order, pos);
        }
    }
    fn release_deferred_key_locked(
        &mut self,
        order: &std::sync::MutexGuard<'_, ()>,
        entry: DeferredKeyRelease,
    ) -> Result<()> {
        let owned = self.keys.remove(&entry.key);
        self.key_flags.remove(&entry.key);
        self.key_pressed_at.remove(&entry.key);
        if !owned {
            return Ok(());
        }
        self.repeat_released(entry.key);
        let input = self.key_scan(entry.key, false, entry.flags);
        self.held_locked(order, true, entry.key, false, true, input)
    }
    /// Modifiers in a key-down packet that neither this client nor another
    /// holds as keys (Moonlight reports Shift/Ctrl/Alt both ways), read under
    /// the HELD lock the caller already holds.
    pub(super) fn synthetic_modifiers(
        &self,
        key: u32,
        reported: u8,
        held: &BTreeMap<(bool, u32), usize>,
    ) -> u8 {
        unheld_modifiers(key, reported, &self.keys, held)
    }
    /// The key's input surrounded by temporary presses of `modifiers`.
    pub(super) fn with_modifiers<R>(
        key: T::Native,
        modifiers: u8,
        always_send_scancodes: bool,
        use_inputs: impl FnOnce(&[T::Native]) -> R,
    ) -> R {
        if modifiers == 0 {
            return use_inputs(&[key]);
        }
        // Grow out from the target so modifiers come up in reverse order.
        let mut chord = [key; 7];
        let mut n = 0;
        for (mask, vk) in [
            (MODIFIER_ALT, 0x12),
            (MODIFIER_CTRL, 0x11),
            (MODIFIER_SHIFT, 0x10),
        ] {
            if modifiers & mask != 0 {
                n += 1;
                chord[3 - n] = Self::keyboard_input(vk, true, 0, always_send_scancodes, None);
                chord[3 + n] = Self::keyboard_input(vk, false, 0, always_send_scancodes, None);
            }
        }
        use_inputs(&chord[3 - n..=3 + n])
    }
    /// One repeat of a held key. The modifiers pressed around it at key-down
    /// are pressed again only while still no client holds them: the repeat
    /// must not release a Shift the user pressed since.
    #[cfg(test)]
    fn repeat_inputs(
        key: u32,
        flags: u8,
        modifiers: u8,
        keys: &BTreeSet<u32>,
        held: &BTreeMap<(bool, u32), usize>,
        always_send_scancodes: bool,
        layout: Option<&T::Layout>,
    ) -> Vec<T::Native> {
        Self::with_modifiers(
            Self::keyboard_input(key, true, flags, always_send_scancodes, layout),
            unheld_modifiers(key, modifiers, keys, held),
            always_send_scancodes,
            <[_]>::to_vec,
        )
    }
    #[cfg(test)]
    pub(super) fn held(
        &self,
        keyboard: bool,
        id: u32,
        down: bool,
        owned: bool,
        input: T::Native,
    ) -> Result<()> {
        let order = SEND_ORDER.lock().unwrap();
        self.held_locked(&order, keyboard, id, down, owned, input)
    }
    pub(super) fn held_locked(
        &self,
        _order: &std::sync::MutexGuard<'_, ()>,
        keyboard: bool,
        id: u32,
        down: bool,
        owned: bool,
        input: T::Native,
    ) -> Result<()> {
        let mut send = None;
        Self::update_held(
            &mut HELD.lock().unwrap(),
            (keyboard, id),
            down,
            owned,
            input,
            |inputs| {
                send = Some(inputs[0]);
                Ok(())
            },
        )?;
        let Some(input) = send else {
            return Ok(());
        };
        let sent = self.send_held(keyboard, id, input);
        if sent.is_err() && down {
            // A refused press is not held, as when it was sent under HELD.
            let mut held = HELD.lock().unwrap();
            match held.get(&(keyboard, id)).copied().unwrap_or(0) {
                0 | 1 => held.remove(&(keyboard, id)),
                count => held.insert((keyboard, id), count - 1),
            };
        }
        sent
    }
    /// Update `held` for releasing an owned key/button and return the release
    /// `T::Native` when this was the last owner.
    fn take_held_release(
        held: &mut BTreeMap<(bool, u32), usize>,
        identity: (bool, u32),
        input: T::Native,
    ) -> Option<T::Native> {
        let mut pending = None;
        let _ = Self::update_held(held, identity, false, true, input, |inputs| {
            pending = Some(inputs[0]);
            Ok(())
        });
        pending
    }
    /// Teardown gets one extra release attempt while `SEND_ORDER` remains
    /// locked. A new client cannot press between the failed up and its retry.
    #[cfg(test)]
    pub(super) fn release_held(
        held: &mut BTreeMap<(bool, u32), usize>,
        identity: (bool, u32),
        input: T::Native,
        mut send: impl FnMut(&[T::Native]) -> Result<()>,
    ) -> Result<()> {
        let Some(input) = Self::take_held_release(held, identity, input) else {
            return Ok(());
        };
        send(&[input]).or_else(|_| send(&[input]))
    }
    pub(super) fn release_owned(&self, keyboard: bool, id: u32, input: T::Native) -> Result<()> {
        let order = SEND_ORDER.lock().unwrap();
        self.release_owned_locked(&order, keyboard, id, input)
    }
    /// Teardown releases an owned key or button with one retry under
    /// `SEND_ORDER` without holding `HELD` across `SendInput`.
    pub(super) fn release_owned_locked(
        &self,
        _order: &std::sync::MutexGuard<'_, ()>,
        keyboard: bool,
        id: u32,
        input: T::Native,
    ) -> Result<()> {
        let pending = {
            let mut held = HELD.lock().unwrap();
            Self::take_held_release(&mut held, (keyboard, id), input)
        };
        let Some(input) = pending else {
            return Ok(());
        };
        self.send_held(keyboard, id, input)
            .or_else(|_| self.send_held(keyboard, id, input))
    }
    pub(super) fn update_held(
        held: &mut BTreeMap<(bool, u32), usize>,
        identity: (bool, u32),
        down: bool,
        owned: bool,
        input: T::Native,
        send: impl FnOnce(&[T::Native]) -> Result<()>,
    ) -> Result<()> {
        let count = held.get(&identity).copied().unwrap_or(0);
        if down {
            // A repeated press of a key or button this client already holds
            // is not sent again, as in Vibepollo: with the host's own repeat
            // it doubled the repeat rate, and a second button-down could
            // become a double-click.
            if count == 0 && !owned {
                send(&[input])?;
            }
            if !owned {
                held.insert(identity, count + 1);
            }
        } else if owned {
            if count <= 1 {
                // Forget the key first: a release Windows refused must not
                // keep it held for every later press and session.
                held.remove(&identity);
                send(&[input])?;
            } else {
                held.insert(identity, count - 1);
            }
        }
        Ok(())
    }
}
// Moonlight 6.2 adds MODIFIER_EXTENDED (0x10) for keys such as keypad
// Enter that share a VK with a non-extended key. Keep this identity through
// held-key ownership, repeats and disconnect cleanup without changing the VK.
const MODIFIER_EXTENDED: u8 = 0x10;
pub(super) const EXPLICIT_EXTENDED_KEY: u32 = 1 << 16;
pub(super) fn legacy_extended_key(key: u16) -> bool {
    // Older/non-Windows clients do not mark these VKs extended. Without E0, media
    // scans become letter keys, browser scans become function keys, and NumLock
    // (0x90, scan 0x45) becomes Pause/Break on `SendInput`.
    matches!(
        key,
        0x21..=0x28 | 0x2c..=0x2e | 0x5b | 0x5c | 0x5d | 0x6f | 0x90 | 0xa3 | 0xa5..=0xb7
    )
}
pub(super) fn mapped_keyboard_identity(
    policy: &butterpollo_input_policy::input_policy::Policy,
    key: u16,
    modifiers: u8,
) -> u32 {
    let mapped = policy.key(key);
    // A remapping chooses the destination key's identity; do not turn it
    // into an extended key merely because the source was.
    keyboard_identity(mapped, if mapped == key { modifiers } else { 0 })
}
pub(super) fn keyboard_identity(key: u16, modifiers: u8) -> u32 {
    u32::from(key)
        | if modifiers & MODIFIER_EXTENDED != 0 && !legacy_extended_key(key) {
            EXPLICIT_EXTENDED_KEY
        } else {
            0
        }
}
pub(super) const MODIFIER_SHIFT: u8 = 0x01;
const MODIFIER_CTRL: u8 = 0x02;
const MODIFIER_ALT: u8 = 0x04;
pub(super) fn is_modifier(key: u32) -> bool {
    matches!(key as u16, 0x10..=0x12 | 0xa0..=0xa5 | 0x5b | 0x5c)
}
fn modifier_held(
    keys: &BTreeSet<u32>,
    held: &BTreeMap<(bool, u32), usize>,
    alternatives: [u32; 3],
) -> bool {
    keys.iter()
        .any(|key| alternatives.contains(&(key & 0xffff)))
        || held
            .keys()
            .any(|(keyboard, key)| *keyboard && alternatives.contains(&(key & 0xffff)))
}
/// The Shift, Ctrl and Alt of `modifiers` that no client holds as keys, to
/// press around `key`; none around a modifier.
fn unheld_modifiers(
    key: u32,
    modifiers: u8,
    keys: &BTreeSet<u32>,
    held: &BTreeMap<(bool, u32), usize>,
) -> u8 {
    if is_modifier(key) {
        return 0;
    }
    let mut synthetic = 0;
    for (mask, alternatives) in [
        (MODIFIER_SHIFT, [0x10, 0xa0, 0xa1]),
        (MODIFIER_CTRL, [0x11, 0xa2, 0xa3]),
        (MODIFIER_ALT, [0x12, 0xa4, 0xa5]),
    ] {
        if modifiers & mask != 0 && !modifier_held(keys, held, alternatives) {
            synthetic |= mask;
        }
    }
    synthetic
}

#[cfg(test)]
mod tests;
