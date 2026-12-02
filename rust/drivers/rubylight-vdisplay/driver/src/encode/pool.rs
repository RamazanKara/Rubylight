//! Three-slot D3D11 encode pool with zero-copy `Place::Direct` swap-chain surface bypass.
//!
//! Adapted from punktfunk's `pf-vdisplay` `encode/pool.rs` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>).
//!
//! When an in-driver encoder is live and accepts the swap chain's composed format/size
//! directly (`Place::Direct`), `offer` skips `CopyResource` entirely and hands the acquired
//! IddCx texture straight to `rlvd-encode`. The drain worker calls `FinishedProcessingFrame`
//! promptly, then waits on `release_event` (bounded by [`BYPASS_HOLD_MS`]) before calling
//! `ReleaseAndAcquireBuffer2` for the next frame so DWM never reclaims the surface mid-encode.
//! When the desktop goes idle, `retain` copies the held surface once into a pool slot so
//! IDR requests can re-encode without waiting for a new desktop composition.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rubylight_vdisplay_proto::encode::slots::{DIRECT, Place, Slots};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Threading::{ResetEvent, SetEvent, WaitForSingleObject};

use crate::direct_3d_device::Direct3DDevice;
use crate::registry::lock;
use crate::worker::OwnedHandle;

/// Number of copy-fallback slots in the pool (2 in flight + 1 being written).
pub const POOL_SLOTS: usize = 3;

/// Maximum time the drain worker waits for the encoder to finish reading a zero-copy
/// `Place::Direct` surface before reclaiming the hold and falling back to slot copies.
pub const BYPASS_HOLD_MS: u32 = 100;

/// One frame handed from the pool to the encode thread.
pub struct TakenFrame {
    pub slot: usize,
    pub texture: ID3D11Texture2D,
    pub format: DXGI_FORMAT,
    pub present_qpc: u64,
    pub source_seq: u64,
}

struct PoolInner {
    slots: Slots,
    textures: [Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>; POOL_SLOTS],
    direct: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC, u64)>,
    source_seq: u64,
    live_gen: u32,
    bypass_enabled: bool,
    expected_width: u32,
    expected_height: u32,
}

/// Shared pool between `rlvd-swapchain` (producer) and `rlvd-encode` (consumer).
pub struct EncodePool {
    device: Arc<Direct3DDevice>,
    inner: Mutex<PoolInner>,
    /// Auto-reset event waking `rlvd-encode` whenever a frame or control op arrives.
    frame_event: OwnedHandle,
    /// Manual-reset event signalled when the encoder releases a held `DIRECT` surface.
    release_event: OwnedHandle,
    bypass_frames: AtomicU64,
    copy_frames: AtomicU64,
    bypass_active: AtomicBool,
}

impl EncodePool {
    pub fn new(device: Arc<Direct3DDevice>) -> Option<Self> {
        let frame_event = OwnedHandle::event(false)?;
        let release_event = OwnedHandle::event(true)?;
        // Initially signalled because nothing is held.
        // SAFETY: `release_event` is our newly created live event.
        unsafe {
            let _ = SetEvent(release_event.as_raw());
        }
        Some(Self {
            device,
            inner: Mutex::new(PoolInner {
                slots: Slots::new(POOL_SLOTS),
                textures: [None, None, None],
                direct: None,
                source_seq: 0,
                live_gen: 0,
                bypass_enabled: false,
                expected_width: 0,
                expected_height: 0,
            }),
            frame_event,
            release_event,
            bypass_frames: AtomicU64::new(0),
            copy_frames: AtomicU64::new(0),
            bypass_active: AtomicBool::new(false),
        })
    }

    pub fn device(&self) -> &Arc<Direct3DDevice> {
        &self.device
    }

    pub fn frame_event_raw(&self) -> HANDLE {
        self.frame_event.as_raw()
    }

    pub fn wake(&self) {
        // SAFETY: `frame_event` is owned by `self` and lives as long as `self`.
        unsafe {
            let _ = SetEvent(self.frame_event.as_raw());
        }
    }

    pub fn stats(&self) -> (bool, u64, u64) {
        (
            self.bypass_active.load(Ordering::Relaxed),
            self.bypass_frames.load(Ordering::Relaxed),
            self.copy_frames.load(Ordering::Relaxed),
        )
    }

    /// Configure whether an encode thread of `generation` is live and whether zero-copy bypass
    /// is allowed. A `live == false` call from a superseded generation is ignored so an exiting
    /// or detached old thread can never clobber a newer session's live state.
    pub fn set_live(
        &self,
        generation: u32,
        live: bool,
        bypass_enabled: bool,
        width: u32,
        height: u32,
    ) {
        let (unhold, should_wake) = {
            let mut g = lock(&self.inner);
            if !live && generation != 0 && g.live_gen != generation {
                return;
            }
            if live {
                g.live_gen = generation;
                g.bypass_enabled = bypass_enabled;
                g.expected_width = width;
                g.expected_height = height;
                let unhold = g.slots.set_live(true);
                (unhold, true)
            } else {
                g.live_gen = 0;
                g.bypass_enabled = false;
                g.expected_width = 0;
                g.expected_height = 0;
                let unhold = g.slots.set_live(false);
                g.direct = None;
                (unhold || true, false)
            }
        };
        if unhold {
            // SAFETY: `release_event` is owned by `self`.
            unsafe {
                let _ = SetEvent(self.release_event.as_raw());
            }
        }
        if should_wake {
            self.wake();
        }
    }

    /// Permanently disable zero-copy `Place::Direct` bypass for the current session (e.g. after
    /// a bypass hold timeout) so subsequent frames use the 3-slot copy pool without stalling DWM.
    pub fn disable_bypass(&self) {
        let mut g = lock(&self.inner);
        g.bypass_enabled = false;
        self.bypass_active.store(false, Ordering::Relaxed);
    }

    /// Offer an acquired IddCx surface inside the acquire window (before
    /// `FinishedProcessingFrame`). Returns `(hold, source_seq, dropped_delta)`.
    /// When `hold` is `true`, the encoder reads `surface` in place (`Place::Direct`) and the
    /// caller MUST wait via [`Self::wait_release`] after `FinishedProcessingFrame`.
    pub fn offer(&self, surface: &ID3D11Texture2D, present_qpc: u64) -> (bool, u64, u64) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `surface` is a live D3D11 texture.
        unsafe { surface.GetDesc(&mut desc) };
        // Hold `Place::Direct` only for 8-bit BGRA swap-chain surfaces. On 64-bit FP16
        // (`RGBA_F16`, HDR/ACM) surfaces, holding the IddCx surface across an encode on a
        // high-refresh virtual display can stall DWM composition; the same-device 3-slot
        // GPU `CopyResource` pool adds ~0.14 ms and keeps DWM + dual-VCN pipelined.
        let direct_format_ok = desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM;
        let single_sample = desc.SampleDesc.Count == 1 && desc.ArraySize == 1;

        let (place, seq, dropped_before, dropped_after_offer) = {
            let mut g = lock(&self.inner);
            let dropped_before = g.slots.dropped();
            g.source_seq += 1;
            let seq = g.source_seq;
            let may_bypass = g.bypass_enabled
                && direct_format_ok
                && single_sample
                && desc.Width == g.expected_width
                && desc.Height == g.expected_height;
            let place = g.slots.offer(|| may_bypass);
            if place == Place::Direct {
                // SAFETY: `release_event` is owned by `self`.
                unsafe {
                    let _ = ResetEvent(self.release_event.as_raw());
                }
                g.direct = Some((surface.clone(), desc, seq));
                g.slots.queue(DIRECT, present_qpc, seq);
            }
            (place, seq, dropped_before, g.slots.dropped())
        };

        match place {
            Place::Direct => {
                self.bypass_active.store(true, Ordering::Relaxed);
                self.bypass_frames.fetch_add(1, Ordering::Relaxed);
                self.wake();
                (
                    true,
                    seq,
                    dropped_after_offer.saturating_sub(dropped_before),
                )
            }
            Place::Slot { slot, .. } => {
                let copied = self.copy_into_slot(slot, surface, &desc);
                let dropped_after = {
                    let mut g = lock(&self.inner);
                    if copied {
                        g.slots.queue(slot, present_qpc, seq);
                        g.slots.dropped()
                    } else {
                        g.slots.pass_failed(slot)
                    }
                };
                if copied {
                    self.copy_frames.fetch_add(1, Ordering::Relaxed);
                    self.wake();
                }
                (false, seq, dropped_after.saturating_sub(dropped_before))
            }
            Place::Drop(total) => (false, seq, total.saturating_sub(dropped_before)),
        }
    }

    /// Wait up to [`BYPASS_HOLD_MS`] after `FinishedProcessingFrame` for the encoder to finish
    /// reading the held `DIRECT` surface. Returns `true` if released cleanly; on `false`, the
    /// hold remains active until the caller flushes/drains or calls [`Self::abort_hold`].
    pub fn wait_release(&self) -> bool {
        // SAFETY: `release_event` is owned by `self`.
        unsafe { WaitForSingleObject(self.release_event.as_raw(), BYPASS_HOLD_MS) == WAIT_OBJECT_0 }
    }

    /// Forcibly record bypass hold debt and release our reference after a flush/wedge fallback.
    pub fn abort_hold(&self) {
        let mut g = lock(&self.inner);
        g.bypass_enabled = false;
        let _ = g.slots.hold_timed_out();
        g.direct = None;
        self.bypass_active.store(false, Ordering::Relaxed);
        // SAFETY: `release_event` is owned by `self`.
        unsafe {
            let _ = SetEvent(self.release_event.as_raw());
        }
    }

    /// Copy the still-acquired `DIRECT` surface into an idle pool slot before returning it to
    /// DWM, so IDR keyframe requests on a static desktop always have a live picture to re-encode.
    pub fn retain_surface(
        &self,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        seq: u64,
    ) -> bool {
        // Reserve the slot out of `free` before dropping the lock so `take_republish` cannot
        // submit it to AMF/NVENC while `copy_into_slot` is recreating or writing its texture.
        let slot = {
            let mut g = lock(&self.inner);
            g.slots.reserve_still_slot()
        };
        let Some(slot) = slot else {
            return false;
        };
        let copied = self.copy_into_slot(slot, surface, desc);
        let mut g = lock(&self.inner);
        g.slots.finish_retain(slot, seq, copied)
    }

    /// Take the next queued frame within `budget` (shedding older frames first) for `generation`.
    pub fn take_within(&self, generation: u32, budget: usize) -> (Option<TakenFrame>, u64) {
        let (taken, shed, unhold) = {
            let mut g = lock(&self.inner);
            if generation != 0 && g.live_gen != generation {
                return (None, 0);
            }
            let (queued, shed, unhold) = g.slots.take_within(budget);
            let taken = queued.and_then(|(slot, present_qpc, source_seq)| {
                if slot == DIRECT {
                    g.direct.as_ref().map(|(tex, desc, _)| TakenFrame {
                        slot: DIRECT,
                        texture: tex.clone(),
                        format: desc.Format,
                        present_qpc,
                        source_seq,
                    })
                } else {
                    g.textures[slot].as_ref().map(|(tex, desc)| TakenFrame {
                        slot,
                        texture: tex.clone(),
                        format: desc.Format,
                        present_qpc,
                        source_seq,
                    })
                }
            });
            if unhold {
                g.direct = None;
            }
            (taken, shed, unhold)
        };
        if unhold {
            // SAFETY: `release_event` is owned by `self`.
            unsafe {
                let _ = SetEvent(self.release_event.as_raw());
            }
        }
        (taken, shed)
    }

    /// Re-take the stashed still picture for a keyframe request when nothing new is queued.
    pub fn take_republish(&self, generation: u32) -> Option<TakenFrame> {
        let mut g = lock(&self.inner);
        if generation != 0 && g.live_gen != generation {
            return None;
        }
        let (slot, _, source_seq) = g.slots.republish()?;
        let (tex, desc) = g.textures[slot].as_ref()?;
        let frame = TakenFrame {
            slot,
            texture: tex.clone(),
            format: desc.Format,
            present_qpc: 0,
            source_seq,
        };
        g.slots.hand_out(slot);
        Some(frame)
    }

    /// Hand `slot` back once the encoder of `generation` has finished reading it.
    pub fn release(&self, generation: u32, slot: usize) {
        let unhold = {
            let mut g = lock(&self.inner);
            if generation != 0 && g.live_gen != generation {
                return;
            }
            let unhold = g.slots.release(slot);
            if unhold {
                g.direct = None;
            }
            unhold
        };
        if unhold {
            // SAFETY: `release_event` is owned by `self`.
            unsafe {
                let _ = SetEvent(self.release_event.as_raw());
            }
        }
    }

    /// Reclaim every slot held by a stopped or detached encode thread of `generation`
    /// (`generation == 0` reclaims unconditionally during monitor teardown or suspend).
    pub fn reclaim(&self, generation: u32) {
        let unhold = {
            let mut g = lock(&self.inner);
            if generation != 0 && g.live_gen != 0 && g.live_gen != generation {
                return;
            }
            let unhold = g.slots.reclaim();
            g.live_gen = 0;
            g.bypass_enabled = false;
            g.direct = None;
            unhold
        };
        if unhold {
            // SAFETY: `release_event` is owned by `self`.
            unsafe {
                let _ = SetEvent(self.release_event.as_raw());
            }
        }
    }

    fn copy_into_slot(
        &self,
        slot: usize,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> bool {
        let dst = {
            let mut g = lock(&self.inner);
            let matches = g.textures[slot].as_ref().is_some_and(|(_, d)| {
                d.Width == desc.Width && d.Height == desc.Height && d.Format == desc.Format
            });
            if !matches {
                let new_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex = None;
                // SAFETY: `new_desc` is a valid plain 2D texture description on `self.device`.
                let res = unsafe {
                    self.device
                        .device
                        .CreateTexture2D(&new_desc, None, Some(&mut tex))
                };
                if let Err(e) = res {
                    dbglog!("[rlvd] encode pool slot {slot} CreateTexture2D failed: {e:?}");
                    return false;
                }
                g.textures[slot] = tex.map(|t| (t, new_desc));
            }
            g.textures[slot].as_ref().map(|(t, _)| t.clone())
        };
        let Some(dst) = dst else {
            return false;
        };
        // SAFETY: `dst` and `surface` live on `self.device` with identical size and format;
        // the immediate context is multithread-protected. Flush immediately so the GPU copy
        // starts executing before `rlvd-encode` submits `dst` to AMF.
        unsafe {
            self.device.device_context.CopyResource(&dst, surface);
            self.device.device_context.Flush();
        }
        true
    }
}
