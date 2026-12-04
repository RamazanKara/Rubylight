//! Virtual HID mouse and Precision Touchpad routing and fallback reporting for [`Injector`].

use super::*;

impl Injector {
    /// Plugs in the virtual mouse for `mouse_mode` auto or virtual_mouse, and takes a share of
    /// the virtual touchpad, which plugs in at the first touchpad packet. Tests use neither.
    pub(super) fn start_virtual_devices(&mut self) {
        if cfg!(test) || !self.policy.mouse {
            return;
        }
        virtual_hid::acquire_cursor_wake();
        self.cursor_wake = true;
        if self.policy.mouse_mode.wants_virtual() {
            virtual_hid::MOUSE.acquire();
            self.virtual_mouse = true;
            let availability = virtual_hid::MOUSE
                .plug(|| butterpollo_input_policy::virtual_hid::HidMouse::new(virtual_hid::SERIAL));
            self.report_virtual_mouse(&availability);
        }
        if self.policy.native_touchpad {
            virtual_hid::TOUCHPAD.acquire();
            self.touchpad = true;
        }
    }
    /// Says why mouse input is injected when the virtual mouse cannot take it: a log line
    /// for `auto`, and a stream warning too when the setting asked for the virtual mouse.
    fn report_virtual_mouse(&self, availability: &virtual_hid::Availability) {
        use butterpollo_input_policy::input_policy::MouseMode;
        use virtual_hid::Availability;
        let asked = self.policy.mouse_mode == MouseMode::VirtualMouse;
        let why = match availability {
            Availability::Ready | Availability::Plugging => {
                tracing::info!(
                    mode = ?self.policy.mouse_mode,
                    "mouse input goes to the virtual mouse once it is plugged in"
                );
                return;
            }
            Availability::NoDriver => {
                "it needs usbip-win2, the USB audio and haptics driver".to_owned()
            }
            Availability::Failed(error) => format!("it could not be plugged in: {error}"),
        };
        if asked {
            tracing::warn!(
                why,
                "mouse input is injected instead of using the virtual mouse"
            );
            self.warnings.set(
                "mouse_virtual_unavailable",
                format!(
                    "Mouse input uses Windows injection instead of the virtual mouse: {why}. Install the USB audio and haptics driver with the setup, or set Mouse input method to Injection."
                ),
            );
        } else {
            tracing::info!(
                why,
                "mouse input is injected: the virtual mouse is unavailable"
            );
        }
    }
    /// Sends inputs as SendInput would, putting mouse input on the virtual mouse while this
    /// stream uses it and it is plugged in, while keeping each mouse button press and release
    /// on the exact route that pressed it. Returns how many of the first inputs went out.
    pub(super) fn deliver(&self, inputs: &[INPUT]) -> usize {
        let routed = self.virtual_mouse && virtual_hid::MOUSE.ready();
        if self.virtual_mouse
            && self
                .virtual_mouse_routed
                .swap(routed, std::sync::atomic::Ordering::Relaxed)
                != routed
        {
            if routed {
                tracing::info!("mouse input goes to the virtual mouse");
            } else {
                tracing::warn!("mouse input is injected: the virtual mouse is gone");
            }
        }
        let forced = self.forced_route.get();
        let from_pending = forced.is_none()
            && !self.pending.inputs.is_empty()
            && std::ptr::eq(inputs.as_ptr(), self.pending.inputs.as_ptr())
            && self.pending.routes.len() == inputs.len();
        let route_of = |i: usize| -> MouseRoute {
            if let Some(route) = forced {
                route
            } else if from_pending {
                self.pending.routes[i]
            } else {
                MouseRoute::Auto
            }
        };
        let any_virtual = match forced {
            Some(MouseRoute::Virtual) => true,
            Some(MouseRoute::Injection) => false,
            Some(MouseRoute::Auto) | None => {
                routed || (from_pending && self.pending.routes.contains(&MouseRoute::Virtual))
            }
        };
        if !any_virtual {
            let sent = (self.inject)(inputs);
            if sent > 0 && virtual_hid::has_mouse_move(inputs) {
                virtual_hid::wake_suppressed_cursor_if_needed();
            }
            tracing::trace!(
                target: "input_timing",
                qpc = virtual_hid::qpc(),
                route = "injection",
                inputs = sent,
                "delivered"
            );
            return sent;
        }
        let mut inject_with_wake = |slice: &[INPUT]| -> usize {
            let sent = (self.inject)(slice);
            if sent > 0 && virtual_hid::has_mouse_move(slice) {
                virtual_hid::wake_suppressed_cursor_if_needed();
            }
            sent
        };
        let sent = deliver_virtual(
            inputs,
            routed,
            route_of,
            &mut inject_with_wake,
            virtual_hid::single_display,
            virtual_hid::apply,
        );
        tracing::trace!(
            target: "input_timing",
            qpc = virtual_hid::qpc(),
            route = "virtual_mouse",
            inputs = sent,
            "delivered"
        );
        sent
    }
    /// A tablet's physical touchpad: its fingers replay on the virtual Precision Touchpad,
    /// plugged in at the first packet with the client's size.
    pub(super) fn touchpad_packet(
        &mut self,
        buttons: u8,
        width_mm: u16,
        height_mm: u16,
        contacts: &[butterpollo_input_policy::virtual_hid::Contact],
    ) {
        use virtual_hid::Availability;
        if !self.touchpad {
            return;
        }
        let now = Instant::now();
        let applied = virtual_hid::TOUCHPAD.with(|pad| {
            pad.apply(contacts, buttons, now);
            (pad.active(), pad.early_contacts)
        });
        let (code, why) = match applied {
            Some((true, _)) => return,
            // Windows reads the configuration at once; this many contacts without it means it
            // took the device as something else.
            Some((false, early)) if early >= 500 => (
                "touchpad_not_precision",
                "Windows did not switch the virtual touchpad to precision touchpad input"
                    .to_owned(),
            ),
            Some(_) => return,
            None => match virtual_hid::TOUCHPAD.plug(move || {
                butterpollo_input_policy::virtual_hid::PrecisionTouchpad::new(
                    width_mm,
                    height_mm,
                    virtual_hid::SERIAL,
                    Instant::now(),
                )
            }) {
                Availability::Ready | Availability::Plugging => {
                    if !self.touchpad_reported {
                        self.touchpad_reported = true;
                        tracing::info!(
                            width_mm,
                            height_mm,
                            "plugging in the virtual touchpad for the device's touchpad"
                        );
                    }
                    return;
                }
                Availability::NoDriver => (
                    "touchpad_no_driver",
                    "the virtual touchpad needs usbip-win2, the USB audio and haptics driver"
                        .to_owned(),
                ),
                Availability::Failed(error) => (
                    "touchpad_failed",
                    format!("the virtual touchpad could not be plugged in: {error}"),
                ),
            },
        };
        self.touchpad_unavailable(code, &why);
    }
    /// Says on the stream card, once per `code`, why the device's touchpad gestures do not reach
    /// Windows.
    pub(super) fn touchpad_unavailable(&mut self, code: &'static str, why: &str) {
        if self.touchpad_warned == Some(code) {
            return;
        }
        self.touchpad_warned = Some(code);
        tracing::warn!(
            why,
            "touchpad gestures from the device do not reach Windows"
        );
        self.warnings.set(
            code,
            format!(
                "Touchpad gestures from this device do not reach Windows: {why}. Turn off touchpad gestures on the device to use its touchpad as a mouse."
            ),
        );
    }
}

/// Routes a batch of `INPUT`s across `SendInput` (`inject`) and the virtual HID mouse
/// (`apply_ops`), querying `single_display` lazily only when an absolute move is present
/// and coalescing consecutive virtual-mouse `Op`s into a single `apply_ops` call.
fn deliver_virtual(
    inputs: &[INPUT],
    routed: bool,
    route_of: impl Fn(usize) -> MouseRoute,
    mut inject: impl FnMut(&[INPUT]) -> usize,
    mut single_display: impl FnMut() -> bool,
    mut apply_ops: impl FnMut(&[virtual_hid::Op]) -> bool,
) -> usize {
    const BATCH_OPS: usize = 64;
    let mut single: Option<bool> = None;
    // One mouse input's steps, on the stack and reused across the pass.
    let mut ops = [virtual_hid::Op::Motion(0, 0); virtual_hid::MAX_OPS];
    // Contiguous virtual-mouse steps coalesced into one `MOUSE.with(...)` call.
    let mut batch_ops = [virtual_hid::Op::Motion(0, 0); BATCH_OPS];
    let mut run_items = [(0usize, MouseRoute::Auto, 0usize, 0usize); BATCH_OPS];
    let mut batch_len = 0usize;
    let mut run_len = 0usize;
    let mut sent = 0usize;
    let mut start = 0usize;

    let flush_run = |batch_ops: &[virtual_hid::Op],
                     batch_len: &mut usize,
                     run_items: &[(usize, MouseRoute, usize, usize)],
                     run_len: &mut usize,
                     sent: &mut usize,
                     inject: &mut dyn FnMut(&[INPUT]) -> usize,
                     apply_ops: &mut dyn FnMut(&[virtual_hid::Op]) -> bool|
     -> bool {
        let items = *run_len;
        if items == 0 {
            return true;
        }
        let ops_slice = &batch_ops[..*batch_len];
        let applied = apply_ops(ops_slice);
        *batch_len = 0;
        *run_len = 0;
        if applied {
            *sent += items;
            return true;
        }
        for &(idx, route, op_start, op_end) in &run_items[..items] {
            let ok = if route == MouseRoute::Virtual {
                ops_slice[op_start..op_end]
                    .iter()
                    .all(|op| matches!(op, virtual_hid::Op::Button(_, false)))
            } else {
                inject(std::slice::from_ref(&inputs[idx])) == 1
            };
            if !ok {
                return false;
            }
            *sent += 1;
        }
        true
    };

    for (i, input) in inputs.iter().enumerate() {
        let mut virtual_entry = None;
        if input.r#type == INPUT_MOUSE {
            let route = route_of(i);
            if route != MouseRoute::Injection && (route != MouseRoute::Auto || routed) {
                // SAFETY: a mouse INPUT holds its MOUSEINPUT in the union.
                let mi = unsafe { input.Anonymous.mi };
                let is_single = if mi.dwFlags.contains(MOUSEEVENTF_MOVE)
                    && mi.dwFlags.contains(MOUSEEVENTF_ABSOLUTE)
                {
                    *single.get_or_insert_with(&mut single_display)
                } else {
                    false
                };
                if let Some(len) = virtual_hid::hid_ops(&mi, is_single, &mut ops) {
                    virtual_entry = Some((route, len));
                }
            }
        }
        let Some((route, len)) = virtual_entry else {
            if run_len > 0 {
                if !flush_run(
                    &batch_ops,
                    &mut batch_len,
                    &run_items,
                    &mut run_len,
                    &mut sent,
                    &mut inject,
                    &mut apply_ops,
                ) {
                    return sent;
                }
                start = i;
            }
            continue;
        };
        // Keys and SendInput-routed mouse inputs before this virtual run go first, in order.
        if run_len == 0 && start < i {
            let n = inject(&inputs[start..i]);
            sent += n;
            if n < i - start {
                return sent;
            }
        }
        if (run_len == BATCH_OPS || batch_len + len > BATCH_OPS)
            && !flush_run(
                &batch_ops,
                &mut batch_len,
                &run_items,
                &mut run_len,
                &mut sent,
                &mut inject,
                &mut apply_ops,
            )
        {
            return sent;
        }
        let op_start = batch_len;
        batch_ops[batch_len..batch_len + len].copy_from_slice(&ops[..len]);
        batch_len += len;
        run_items[run_len] = (i, route, op_start, batch_len);
        run_len += 1;
        start = i + 1;
    }
    if run_len > 0
        && !flush_run(
            &batch_ops,
            &mut batch_len,
            &run_items,
            &mut run_len,
            &mut sent,
            &mut inject,
            &mut apply_ops,
        )
    {
        return sent;
    }
    if start < inputs.len() {
        sent += inject(&inputs[start..]);
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn key_input(vk: u16) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    #[test]
    fn coalesces_consecutive_virtual_mouse_ops_and_skips_display_query_for_relative() {
        let inputs = [
            mouse_input(MOUSEEVENTF_MOVE, 3, -2),
            mouse_input(MOUSEEVENTF_MOVE, 4, 5),
            mouse_input(MOUSEEVENTF_LEFTDOWN, 0, 0),
            key_input(0x41),
            mouse_input(MOUSEEVENTF_LEFTUP, 0, 0),
        ];
        let mut display_queries = 0usize;
        let mut injected_counts = Vec::new();
        let mut applied_batches = Vec::new();
        let sent = deliver_virtual(
            &inputs,
            true,
            |_| MouseRoute::Auto,
            |slice| {
                injected_counts.push(slice.len());
                slice.len()
            },
            || {
                display_queries += 1;
                true
            },
            |ops| {
                applied_batches.push(ops.to_vec());
                true
            },
        );
        assert_eq!(sent, 5);
        assert_eq!(
            display_queries, 0,
            "relative inputs must not query SM_CMONITORS"
        );
        assert_eq!(injected_counts, [1]);
        assert_eq!(
            applied_batches,
            vec![
                vec![
                    virtual_hid::Op::Motion(3, -2),
                    virtual_hid::Op::Motion(4, 5),
                    virtual_hid::Op::Button(
                        butterpollo_input_policy::virtual_hid::button::LEFT,
                        true
                    ),
                ],
                vec![virtual_hid::Op::Button(
                    butterpollo_input_policy::virtual_hid::button::LEFT,
                    false,
                )],
            ]
        );
    }

    #[test]
    fn absolute_mouse_queries_single_display_once_per_batch() {
        let abs = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        let inputs = [mouse_input(abs, 1000, 2000), mouse_input(abs, 3000, 4000)];
        let mut display_queries = 0usize;
        let mut applied_batches = Vec::new();
        let sent = deliver_virtual(
            &inputs,
            true,
            |_| MouseRoute::Auto,
            |slice| slice.len(),
            || {
                display_queries += 1;
                true
            },
            |ops| {
                applied_batches.push(ops.to_vec());
                true
            },
        );
        assert_eq!(sent, 2);
        assert_eq!(display_queries, 1);
        assert_eq!(applied_batches.len(), 1);
        assert_eq!(applied_batches[0].len(), 2);
    }
}
