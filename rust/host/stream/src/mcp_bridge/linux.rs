//! Approved control on the current graphical login. Linux has no verified isolated
//! spectator lease. Never redirect a request for one to a physical monitor.
use super::*;
use butterpollo_session::mcp_bridge::{build_hotkey_sequence, map_logical_to_virtual_desktop};
use butterpollo_win_io::input::agent::{self, Input, Target};
use rubylight_native_api::mcp_ipc::{MouseActionKind as Action, MouseButton};

fn unavailable(error: anyhow::Error) -> McpIpcError {
    McpIpcError::new(
        McpErrorCode::Unsupported,
        format!("Linux desktop unavailable: {error:#}"),
    )
}
fn refused(error: anyhow::Error) -> McpIpcError {
    McpIpcError::new(
        McpErrorCode::Internal,
        format!("Linux input failed: {error:#}"),
    )
}
fn button_number(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
    }
}

fn geometry(target: &Target) -> DisplayGeometry {
    // Compositors can use fractional scale and rotate individual monitors. Use the actual
    // logical dimensions instead of rounding a scale and reconstructing them.
    DisplayGeometry {
        stream_width: target.pixels.0,
        stream_height: target.pixels.1,
        logical_width: target.monitor.width,
        logical_height: target.monitor.height,
        dpi_scale: target.pixels.0 as f32 / target.monitor.width as f32,
        display_id: None,
        spectator_isolated: false,
    }
}

impl StreamMcpBackend {
    pub(super) fn linux_target(&self) -> Result<Target, McpIpcError> {
        let sessions = self.active_sessions();
        let mut names = sessions.iter().map(|s| self.active_stream_output(Some(s)));
        // A shared desktop is addressable only if every active stream agrees on one
        // output. An ending stream must never send an action back to the primary.
        let name = match names.next() {
            Some(Some(name)) if names.all(|n| n.as_ref() == Some(&name)) => name,
            None if self.active_session().is_none() => String::new(),
            _ => {
                return Err(McpIpcError::new(
                    McpErrorCode::Unsupported,
                    "the streams do not identify a single desktop output",
                ));
            }
        };
        Target::find(&name).map_err(unavailable)
    }

    pub(super) fn linux_geometry(&self) -> Option<DisplayGeometry> {
        self.physical_input_monitor
            .enforced
            .load(Ordering::Acquire)
            .then(|| self.linux_target().ok().map(|t| geometry(&t)))
            .flatten()
    }

    pub(super) fn check_linux_desktop(&self, guard: &ExecutionGuard) -> Result<(), McpIpcError> {
        if butterpollo_win_io::workstation::approval::showing() {
            return Err(McpIpcError::new(
                McpErrorCode::Preempted,
                "a local Work approval is open",
            ));
        }
        if self.verified_spectator_for_guard(guard)?.is_some() {
            return Err(McpIpcError::new(
                McpErrorCode::Unsupported,
                "Linux cannot verify spectator isolation",
            ));
        }
        if !self.physical_input_monitor.enforced.load(Ordering::Acquire)
            || !self.physical_input_monitor_healthy()
        {
            return Err(McpIpcError::new(
                McpErrorCode::Preempted,
                "physical input monitoring is unavailable",
            ));
        }
        agent::check_desktop().map_err(unavailable)?;
        guard.check_human_epoch()
    }

    pub(super) fn capture_linux(
        &self,
        guard: &ExecutionGuard,
    ) -> Result<(u32, u32, Vec<u8>, u64), McpIpcError> {
        self.check_linux_desktop(guard)?;
        let target = self.linux_target()?;
        guard.check_human_epoch()?;
        let (w, h, rgba) = butterpollo_win_graphics::capture::capture_output_rgba(&target.name)
            .map_err(unavailable)?;
        self.check_linux_desktop(guard)?;
        if target != self.linux_target()? || target.pixels != (w, h) {
            return Err(McpIpcError::new(
                McpErrorCode::Preempted,
                "the capture output changed",
            ));
        }
        guard.check_human_epoch()?;
        Ok((w, h, rgba, self.frame_seq.fetch_add(1, Ordering::Relaxed)))
    }

    /// The agent owns a separate keyboard and pointer. Any interruption, failed write or
    /// mid-action revocation drops these devices, including every partially pressed chord.
    fn linux_input(
        &self,
        guard: &ExecutionGuard,
        use_input: impl FnOnce(&Input, &dyn Fn() -> Result<(), McpIpcError>) -> Result<(), McpIpcError>,
    ) -> Result<(), McpIpcError> {
        self.check_linux_desktop(guard)?;
        let mut slot = self.agent_input.lock().unwrap_or_else(|e| e.into_inner());
        let target = self.linux_target()?;
        let input = match slot.take() {
            Some(devices) => devices,
            None => Input::open().map_err(unavailable)?,
        };
        let recheck = || {
            self.check_linux_desktop(guard)?;
            if self.linux_target()? != target {
                return Err(McpIpcError::new(
                    McpErrorCode::Preempted,
                    "the selected display changed",
                ));
            }
            guard.check_human_epoch()
        };
        recheck()?;
        use_input(&input, &recheck)?;
        guard.check_human_epoch()?;
        *slot = Some(input);
        Ok(())
    }

    pub(super) fn linux_mouse(
        &self,
        req: &MouseActionReq,
        geom: &DisplayGeometry,
        guard: &ExecutionGuard,
    ) -> Result<(), McpIpcError> {
        self.check_linux_desktop(guard)?;
        let target = self.linux_target()?;
        if *geom != geometry(&target) {
            return Err(McpIpcError::new(
                McpErrorCode::Preempted,
                "desktop geometry changed",
            ));
        }
        let point =
            |x, y| map_logical_to_virtual_desktop(geom, x, y, target.monitor, target.desktop);
        let start = match (req.x, req.y) {
            (Some(x), Some(y)) => Some(point(x, y)?),
            (None, None) if !matches!(req.kind, Action::Move | Action::Drag) => None,
            _ => {
                return Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "missing mouse coordinates",
                ));
            }
        };
        let end = match (req.kind, req.to_x, req.to_y) {
            (Action::Drag, Some(x), Some(y)) => Some(point(x, y)?),
            (Action::Drag, ..) => {
                return Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "missing drag destination",
                ));
            }
            _ => None,
        };
        let button = if req.kind == Action::RightClick {
            3
        } else {
            button_number(req.button.unwrap_or(MouseButton::Left))
        };
        self.linux_input(guard, |input, check| {
            if target != self.linux_target()? {
                return Err(McpIpcError::new(
                    McpErrorCode::Preempted,
                    "desktop layout changed",
                ));
            }
            if let Some(at) = start {
                guard.check_human_epoch()?;
                input.pointer(at).map_err(refused)?;
            }
            let press = |down| input.button(button, down).map_err(refused);
            match req.kind {
                Action::Move => Ok(()),
                Action::Click | Action::DoubleClick | Action::RightClick => {
                    let clicks = if req.kind == Action::DoubleClick {
                        2
                    } else {
                        1
                    };
                    for _ in 0..clicks {
                        check()?;
                        press(true)?;
                        press(false)?;
                    }
                    Ok(())
                }
                Action::Down | Action::Up => {
                    check()?;
                    press(req.kind == Action::Down)
                }
                Action::Drag => {
                    check()?;
                    press(true)?;
                    check()?;
                    input
                        .pointer(end.expect("drag checked above"))
                        .map_err(refused)?;
                    press(false)
                }
                Action::Scroll => {
                    check()?;
                    input.scroll(req.scroll_x, req.scroll_y).map_err(refused)
                }
            }
        })
    }

    pub(super) fn linux_text(&self, text: &str, guard: &ExecutionGuard) -> Result<(), McpIpcError> {
        self.linux_input(guard, |input, check| {
            send_text_guarded_chunks(text, TEXT_INPUT_CHUNK_SIZE, check, |chunk| {
                for &event in chunk {
                    guard.check_human_epoch()?;
                    input.key(event).map_err(refused)?;
                }
                Ok(())
            })
        })
    }

    pub(super) fn linux_hotkey(
        &self,
        keys: &[String],
        guard: &ExecutionGuard,
    ) -> Result<(), McpIpcError> {
        let chord = build_hotkey_sequence(keys)?;
        self.linux_input(guard, |input, _| {
            for (vk, down) in chord {
                guard.check_human_epoch()?;
                input
                    .key(TextKeyEvent::VirtualKey { vk, down })
                    .map_err(refused)?;
            }
            Ok(())
        })
    }

    pub(super) fn release_linux(&self) {
        self.agent_input
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

pub(super) fn panic_hotkey(
    spec: &str,
    callback: Arc<dyn Fn() + Send + Sync>,
) -> Option<butterpollo_win_io::hotkey::Hotkey> {
    let parsed = parse_panic_hotkey(spec)?;
    butterpollo_win_io::hotkey::Hotkey::register(parsed.vk, parsed.modifiers, move || callback())
        .inspect_err(|error| tracing::warn!(%error, "could not watch the MCP panic shortcut"))
        .ok()
}
