//! Fence-ring delivery, reshape handling, and periodic health checks
//! for Rubylight virtual display driver frame push sessions.

use super::*;

/// Convert a stream frame period into a millihertz rate hint for the driver's ring header
/// (`0` when unset).
pub(super) fn period_to_millihz(period: Duration) -> u32 {
    if period.is_zero() {
        return 0;
    }
    (1_000_000_000_000u128 / period.as_nanos().max(1)).clamp(1_000, 1_000_000) as u32
}

/// The stream's rate as a driver with `caps` may know it. A ring of converted pictures lets the
/// driver skip those that come faster, and the last one before motion stops can be among them. A
/// driver that doesn't see to that itself converts every picture instead (`0`): the host can only
/// get it by having every window on the PC drawn again, beside a running game many times a second.
pub(super) fn rate_hint(rate_mhz: u32, converts: bool, caps: u32) -> u32 {
    if converts && caps & CAP_LAST_PICTURE == 0 {
        0
    } else {
        rate_mhz
    }
}

impl Session {
    pub(in crate::capture) fn set_claim_grid(&mut self, grid: Arc<Mutex<ClaimGrid>>) {
        self.claim_grid = Some(grid);
        self.sync_stream_rate(true);
    }

    pub(super) fn sync_stream_rate(&mut self, force: bool) {
        let rate_mhz = self
            .claim_grid
            .as_ref()
            .map(|grid| period_to_millihz(grid.lock().unwrap().period))
            .unwrap_or(0);
        let converts = self.ring.fences.direct.is_some();
        let rate_mhz = rate_hint(rate_mhz, converts, self.control.caps());
        if force || rate_mhz != self.last_stream_rate_mhz {
            self.last_stream_rate_mhz = rate_mhz;
            self.ring.section.header().set_stream_rate_mhz(rate_mhz);
        }
    }

    /// Hand the current fence ring to the driver, importing its textures into the compute
    /// copy handoff when not reading in place.
    pub(super) fn deliver(&mut self) -> Result<()> {
        if !self.zero_copy && self.wants_handoff {
            if self.pool.compute.is_none() {
                match crate::compute::Handoff::new(self.compute.clone(), &self.gpu) {
                    Ok(handoff) => self.pool.compute = Some(handoff),
                    Err(error) => {
                        self.pool.warnings.set("capture_compute", &format!("Compute capture copies unavailable ({error:#}); copying on the graphics queue. Lower game GPU load or update the graphics driver if capture stutters."));
                        self.wants_handoff = false;
                    }
                }
            }
            if let Some(handoff) = &mut self.pool.compute {
                let imported = self.ring.slots.iter().try_for_each(|slot| {
                    handoff.import_shared(&slot.texture, HANDLE(slot.shared.as_raw_handle()))
                });
                if let Err(error) = imported {
                    self.pool.warnings.set("capture_compute", &format!("The Rubylight frame ring cannot use compute copies ({error:#}); copying on the graphics queue."));
                    self.pool.compute = None;
                    self.wants_handoff = false;
                }
            }
        }
        self.sync_stream_rate(true);
        let layout = self.ring.layout;
        let mut delivery = Delivery {
            remote: &self.remote,
            values: Vec::new(),
            adopted: false,
        };
        let mut textures = [0; ring::MAX_SLOTS];
        for (value, slot) in textures.iter_mut().zip(&self.ring.slots) {
            *value = delivery.send(HANDLE(slot.shared.as_raw_handle()))?;
        }
        let ring_req = SetFrameRingRequest {
            session_id: self.monitor.session_id,
            generation: layout.generation,
            slot_count: layout.slot_count,
            width: layout.width,
            height: layout.height,
            format: layout.format,
            header_bytes: ring::SECTION_BYTES as u32,
            adapter_luid_low: self.adapter.0,
            adapter_luid_high: self.adapter.1,
            header_section: delivery.send(HANDLE(self.ring.section.handle.as_raw_handle()))?,
            event: delivery.send(self.frame.raw())?,
            textures,
        };
        let [written, released] = &self.ring.fences.handles;
        let request = SetFenceRingRequest {
            ring: ring_req,
            written_fence: delivery.send(HANDLE(written.as_raw_handle()))?,
            released_fence: delivery.send(HANDLE(released.as_raw_handle()))?,
        };
        if let Some(conversion) = self.ring.fences.direct {
            let direct = SetDirectRingRequest {
                fenced: request,
                conversion,
            };
            direct
                .validate()
                .map_err(|e| anyhow::anyhow!("direct ring request: {e}"))?;
            self.control
                .set_direct_ring(&direct)
                .context("the Rubylight display driver refused direct conversion")?;
        } else {
            request
                .validate()
                .map_err(|e| anyhow::anyhow!("frame ring request: {e}"))?;
            self.control
                .set_fence_ring(&request)
                .context("the Rubylight display driver refused the frame ring")?;
        }
        delivery.adopted = true;
        Ok(())
    }

    /// Rebuild the ring at the shape the driver reported, before any frame was taken.
    pub(super) fn reshape(&mut self, width: u32, height: u32, format: u32) -> Result<()> {
        self.reshapes += 1;
        anyhow::ensure!(
            self.reshapes <= RESHAPES_BEFORE_FIRST_FRAME,
            "the Rubylight display surface keeps changing shape"
        );
        let mut layout = self.ring.layout;
        layout.width = width;
        layout.height = height;
        layout.format = format;
        tracing::info!(
            width,
            height,
            format,
            "rebuilding the Rubylight frame ring for the composed surface"
        );
        self.replace_ring(layout)
    }

    /// A new ring of RGB pictures.
    pub(super) fn replace_ring(&mut self, mut layout: Layout) -> Result<()> {
        layout.generation = next_generation(layout.generation);
        let flags = self
            .control
            .query(self.monitor.session_id)
            .map_or(0, |status| status.flags);
        let next = Ring::fenced(
            &self.gpu,
            self.compute.clone(),
            layout,
            ring_access(self.gpu.vendor, self.control.caps(), flags),
            self.zero_copy,
            Some(self.remote.clone()),
        )?;
        self.hand_over(next)
    }

    /// Old readers keep their own fences, imports and conversion until the last
    /// clone drops. Never reinterpret or reuse any slot of the old generation.
    pub(super) fn hand_over(&mut self, next: Ring) -> Result<()> {
        let layout = next.layout;
        let old_keys: Vec<usize> = self
            .ring
            .slots
            .iter()
            .map(|slot| slot.texture.as_raw() as usize)
            .collect();
        if next.fences.direct.is_some() {
            // The YUV slots were made while RGB went on. Only retire it if the
            // driver still approves this acquisition.
            anyhow::ensure!(
                self.ring.section.header().begin_direct_switch(),
                "display eligibility changed while preparing YUV slots"
            );
        }
        self.last_desktop = None;
        // Synchronously clear and drain the previous fence ring before dropping
        // its shared D3D12 resources (#148).
        self.clear_ring();
        self.ring = next;
        // Evict old ring textures from `Handoff::imported` / caches after
        // `Fences::drop` drained their `Compute::foreign` references so
        // copy-mode reshapes and `Verdict::Renew` never leak 8 full-frame textures.
        self.pool.forget_source_keys(&old_keys);
        self.compute = self.ring.fences.compute.clone();
        self.consumer = Consumer::new(layout.generation, layout.slot_count);
        self.slow_conversions = false;
        self.copy_times.new_ring();
        self.opened = Instant::now();
        self.next_check = self.opened;
        self.counted = (self.opened, Counters::default());
        if self.started {
            self.startup = self.opened;
        }
        self.started = false;
        self.deliver()
    }

    pub(super) fn check(&mut self) -> Result<()> {
        if let Some(loss) = crate::device_loss::DeviceLost::d3d11(&self.gpu.device) {
            return Err(loss.into());
        }
        if let Some(loss) = crate::device_loss::DeviceLost::d3d12(&self.compute.device) {
            return Err(loss.into());
        }
        self.sync_stream_rate(false);
        let header = self.ring.section.header();
        let status = header.status();
        let ordering_failed = self.ring.fences.failed.load(Ordering::Acquire);
        let queue_stuck = self.ring.fences.compute.is_stuck();
        let surface = header.surface();
        if self.ring.fences.direct.is_some()
            && !ordering_failed
            && !queue_stuck
            && let Some(reason) = self.slow_conversions.then_some(Why::Slow).or_else(|| {
                direct::refusal(
                    status.0,
                    surface,
                    self.ring.layout,
                    self.started,
                    self.opened.elapsed(),
                )
            })
        {
            self.conversion = State::Back(reason);
            tracing::warn!(
                ?reason,
                detail = status.1,
                "returning to RGB capture after direct conversion failed"
            );
            let layout = direct::rgb_layout_after_refusal(self.ring.layout, reason, surface);
            return self.return_to_rgb_with(layout);
        }
        if let Some(reason) = fence_failure_reason(
            status.0,
            self.started,
            self.opened.elapsed(),
            header.counters(),
            ordering_failed,
            queue_stuck,
        ) {
            self.ring.fences.failed.store(true, Ordering::Release);
            if d3d11_may_help(reason) {
                self.control
                    .report(self.monitor.registration, Event::CopyTimeout);
            }
            bail!("GPU fence transport {reason}; reopen capture")
        }
        match verdict(status, header.surface(), self.started) {
            Verdict::Fine => {}
            Verdict::Renew => {
                // Same shape, new resources and fences: all old frame readers keep their
                // own ownership until done. This is not an unstable-shape retry.
                if self.ring.fences.direct.is_some() {
                    self.conversion = State::Ready;
                    return self.return_to_rgb();
                }
                return self.replace_ring(self.ring.layout);
            }
            Verdict::Reshape(width, height, format) => return self.reshape(width, height, format),
            Verdict::DeviceLost => {
                // The driver lost its own device even where this process's
                // host devices above still probe healthy: report the same
                // typed loss, so recovery does not treat it as a generic
                // reopen that skips device-loss handling.
                return Err(crate::device_loss::DeviceLost(
                    windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED.0,
                )
                .into());
            }
            Verdict::Fail(message) => bail!(message),
        }
        let counters = header.counters();
        if self.counted.0.elapsed() >= COUNTERS_EVERY {
            crate::compute::drain_retained();
            let last = std::mem::replace(&mut self.counted, (Instant::now(), counters)).1;
            tracing::debug!(
                target: "idd_push",
                acquired = counters.acquired.saturating_sub(last.acquired),
                pushed = counters.pushed.saturating_sub(last.pushed),
                dropped = counters.dropped.saturating_sub(last.dropped),
                overwritten = counters.overwritten.saturating_sub(last.overwritten),
                "Rubylight frame ring counters"
            );
        }
        if self.started {
            anyhow::ensure!(
                !stalled(header.heartbeat(), qpc_now(), qpc_frequency(), DRAIN_STALL),
                "the Rubylight display driver stopped delivering frames"
            );
        } else {
            anyhow::ensure!(
                self.startup.elapsed() < FIRST_FRAME_TIMEOUT,
                "the Rubylight display driver delivered no frame"
            );
        }
        Ok(())
    }
}
