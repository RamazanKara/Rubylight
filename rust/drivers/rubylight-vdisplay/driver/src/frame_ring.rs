//! The driver's half of the frame ring (`rubylight_vdisplay_proto::ring`): the handles the
//! host handed over, and the textures (and a fence ring's fences) opened from them on the
//! rendering device.
//!
//! Dual-mode:
//! - [`OpenRing12`] opens the ring's textures and `(written, released)` fences directly on an
//!   `ID3D12Device` and pushes through the swap-chain worker's own D3D12 queue
//!   ([`crate::copier::Copier`]), beside the 3D queue.
//! - [`OpenRing11`] opens fenced or keyed-mutex rings on the IddCx 1.10 fallback `ID3D11Device`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rubylight_vdisplay_proto::control::{DirectRgb, SetFrameRingRequest};
use rubylight_vdisplay_proto::ring::{self, Claim, Header, Kind, Picker, SlotMeta, Token};
use wdk_sys::NTSTATUS;
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Device1,
    ID3D11Device5, ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Device, ID3D12Fence,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile};
use windows::Win32::System::Threading::SetEvent;
use windows::core::Interface;

use crate::copier::{Copier, CopyError, direct::Direct};
use crate::direct_3d_device::{Direct3DDevice, luid_key};
use crate::worker::{OwnedHandle, OwnedView};

/// A ring the host handed over. Owns the header view, the event, the texture handles and a
/// fence ring's two fence handles, and closes them when the last holder (the monitor or the
/// worker) drops it.
pub struct RingHandles {
    pub generation: u32,
    pub slot_count: usize,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    /// The adapter the host created the textures on.
    pub adapter: LUID,
    view: OwnedView,
    event: OwnedHandle,
    textures: Vec<OwnedHandle>,
    /// A fence ring's written and released fences; `None` for a keyed-mutex ring.
    fences: Option<(OwnedHandle, OwnedHandle)>,
    /// The IOCTL describes the RGB input. Only this immutable generation can name YUV slots.
    conversion: Option<DirectRgb>,
    direct_failed: AtomicBool,
    /// The producer's sequence and which slot carries which publish. Lives with the ring, not
    /// the worker, so a swap chain reassigned onto the same ring continues the sequence the
    /// host's `Consumer` expects.
    picker: Mutex<Picker>,
}

fn handle(value: u64) -> HANDLE {
    HANDLE(value as usize as *mut core::ffi::c_void)
}

impl RingHandles {
    /// Adopt a validated request's handles, plus a fence ring's `(written, released)` fence
    /// handles. The header is mapped first, and only a mapping that succeeds adopts anything:
    /// on `Err` no handle is owned (or closed) here, and the host reaps them all.
    pub fn adopt(
        req: &SetFrameRingRequest,
        fences: Option<(u64, u64)>,
        conversion: Option<DirectRgb>,
    ) -> Result<Self, NTSTATUS> {
        let section = handle(req.header_section);
        // SAFETY: `section` is a handle value the host duplicated into this process. A value
        // that is not a section of at least HEADER_BYTES fails the call and maps nothing.
        let base = unsafe {
            MapViewOfFile(
                section,
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
                ring::HEADER_BYTES,
            )
        };
        if base.Value.is_null() {
            dbglog!("[rlvd] SET_FRAME_RING: header section did not map; nothing adopted");
            return Err(crate::STATUS_INVALID_PARAMETER);
        }
        // SAFETY: `base` is the one view of `section` just mapped, and the host transferred
        // the section handle with the request.
        let view = unsafe { OwnedView::from_raw(base.Value, OwnedHandle::from_raw(section)) };
        // SAFETY: transferred with the request, as above.
        let event = unsafe { OwnedHandle::from_raw(handle(req.event)) };
        let slot_count = req.slot_count as usize;
        let textures = req.textures[..slot_count]
            .iter()
            // SAFETY: transferred with the request, as above.
            .map(|&h| unsafe { OwnedHandle::from_raw(handle(h)) })
            .collect();
        // SAFETY: transferred with the request, as above.
        let fences = fences.map(|(written, released)| unsafe {
            (
                OwnedHandle::from_raw(handle(written)),
                OwnedHandle::from_raw(handle(released)),
            )
        });
        let handles = Self {
            generation: req.generation,
            slot_count,
            width: req.width,
            height: req.height,
            format: req.format,
            adapter: LUID {
                LowPart: req.adapter_luid_low,
                HighPart: req.adapter_luid_high,
            },
            view,
            event,
            textures,
            fences,
            conversion,
            direct_failed: AtomicBool::new(false),
            picker: Mutex::new(Picker::new(slot_count)),
        };
        handles.header().set_status(ring::STATUS_WAITING, 0);
        Ok(handles)
    }

    /// Give every handle back unclosed (the IOCTL fails after all); only our view of the
    /// header is unmapped.
    pub fn into_unowned(self) {
        self.view.into_unowned();
        self.event.into_unowned();
        for t in self.textures {
            t.into_unowned();
        }
        if let Some((written, released)) = self.fences {
            written.into_unowned();
            released.into_unowned();
        }
    }

    pub fn kind(&self) -> Kind {
        if self.fences.is_some() {
            Kind::Fence
        } else {
            Kind::KeyedMutex
        }
    }

    pub fn header(&self) -> Header<'_> {
        // The view is page-aligned and HEADER_BYTES long, so it holds HEADER_WORDS aligned
        // u64 words; AtomicU64 has u64's layout, and both processes access them atomically.
        #[allow(clippy::cast_ptr_alignment)]
        let words = self.view.base().cast::<AtomicU64>().cast_const();
        // SAFETY: as above; the view lives as long as `self`, which the slice borrows.
        let words = unsafe { core::slice::from_raw_parts(words, ring::HEADER_WORDS) };
        Header::new(words).expect("the mapped header holds HEADER_WORDS words")
    }

    fn signal(&self) {
        // SAFETY: our own event handle, open while `self` lives.
        let _ = unsafe { SetEvent(self.event.as_raw()) };
    }

    pub fn is_direct(&self) -> bool {
        self.conversion.is_some()
    }

    /// Withdraw an outstanding offer without disturbing RGB publication.
    pub fn cancel_preparation(&self) {
        let header = self.header();
        if matches!(
            header.direct_setup(),
            ring::DirectSetup::Requested | ring::DirectSetup::Ready
        ) {
            header.direct_prepared(false);
        }
    }

    /// A later retained snapshot or swap-chain reassignment must not overwrite this
    /// generation's failure. The host can replace it immediately with an RGB ring.
    pub fn reject_direct(&self, detail: u32) {
        self.reject_direct_with(ring::STATUS_DIRECT_UNAVAILABLE, detail);
    }

    /// End this direct generation with a specific ring status (such as
    /// `STATUS_SIZE_MISMATCH` / `STATUS_FORMAT_MISMATCH` on a mid-stream shape
    /// change) and wake the host immediately.
    pub fn reject_direct_with(&self, status: u32, detail: u32) {
        if self.is_direct() && !self.direct_failed.swap(true, Ordering::AcqRel) {
            self.header().set_status(status, detail);
            self.signal();
        }
    }

    pub fn open_failed(&self, status: u32, detail: u32) {
        if self.is_direct()
            && !matches!(
                status,
                ring::STATUS_DEVICE_LOST | ring::STATUS_WRONG_ADAPTER
            )
        {
            self.reject_direct(detail);
        } else {
            self.header().set_status(status, detail);
        }
    }
}

pub use crate::frame_retry::{Frame, Pushed};

/// Why a ring did not open: a `ring::STATUS_*` and its detail for the header.
pub type OpenError = (u32, u32);

pub fn qpc_now() -> u64 {
    let mut now = 0i64;
    // SAFETY: writes only the live local.
    let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now.max(0) as u64
}

fn make_meta(seq: u32, frame: Frame) -> SlotMeta {
    SlotMeta {
        seq: u64::from(seq),
        present_qpc: frame.present_qpc,
        acquire_qpc: frame.acquire_qpc,
        publish_qpc: qpc_now(),
        frame_number: frame.frame_number,
    }
}

// ---------------------------------------------------------------------------
// IddCx 1.11 D3D12 ring (`OpenRing12`)
// ---------------------------------------------------------------------------

/// A D3D12 texture's `(width, height, format)`. Texture widths fit in 32 bits.
#[allow(clippy::cast_possible_truncation)]
pub fn shape12(desc: &D3D12_RESOURCE_DESC) -> (u32, u32, u32) {
    (desc.Width as u32, desc.Height, desc.Format.0 as u32)
}

struct Fences12 {
    written: ID3D12Fence,
    released: ID3D12Fence,
}

/// D3D12-opened fence ring. Field order drops D3D12 resources/fences before `handles` closes
/// the duplicated NT handles and header view.
pub struct OpenRing12 {
    slots: Vec<ID3D12Resource>,
    fences: Fences12,
    direct: Option<Arc<Direct>>,
    handles: Arc<RingHandles>,
}

impl OpenRing12 {
    /// Open `handles`' textures and `(written, released)` fences on `d3d12`.
    pub fn open(
        handles: Arc<RingHandles>,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &Copier,
    ) -> Result<Self, OpenError> {
        if luid_key(handles.adapter) != luid_key(device.luid) {
            return Err((ring::STATUS_WRONG_ADAPTER, device.luid.LowPart));
        }
        if handles.direct_failed.load(Ordering::Acquire) {
            return Err((ring::STATUS_DIRECT_UNAVAILABLE, 0));
        }
        let Some((written_h, released_h)) = &handles.fences else {
            return Err((ring::STATUS_OPEN_FAILED, 0));
        };
        // A card that was just reset opens nothing either, but says nothing about D3D12 on it.
        let failed = |e: windows::core::Error| {
            // SAFETY: plain query of the live device.
            let status = match unsafe { d3d12.GetDeviceRemovedReason() } {
                Ok(()) => ring::STATUS_OPEN_FAILED,
                Err(_) => ring::STATUS_DEVICE_LOST,
            };
            (status, e.code().0 as u32)
        };
        let direct = handles
            .conversion
            .map(|config| copier.prepare_direct(d3d12, config))
            .transpose()
            .map_err(failed)?;
        let mut slots = Vec::with_capacity(handles.slot_count);
        for texture in &handles.textures {
            let mut opened: Option<ID3D12Resource> = None;
            // SAFETY: `texture` is a shared NT handle transferred by the host and alive for
            // `handles`; `opened` is a live out-param.
            unsafe { d3d12.OpenSharedHandle(texture.as_raw(), &mut opened) }.map_err(failed)?;
            let texture = opened.ok_or((ring::STATUS_OPEN_FAILED, 0))?;
            // SAFETY: plain query of the live resource.
            let desc = unsafe { texture.GetDesc() };
            if let Some(conversion) = &direct {
                if !conversion.supports_target(&desc) {
                    return Err((ring::STATUS_DIRECT_UNAVAILABLE, desc.Format.0 as u32));
                }
            } else if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                || desc.Width > u64::from(u32::MAX)
                || shape12(&desc) != (handles.width, handles.height, handles.format)
                || desc.DepthOrArraySize != 1
                || desc.MipLevels != 1
                || desc.SampleDesc.Count != 1
            {
                return Err((ring::STATUS_OPEN_FAILED, 0));
            }
            slots.push(texture);
        }
        let open_fence = |h: &OwnedHandle| -> Result<ID3D12Fence, OpenError> {
            let mut fence: Option<ID3D12Fence> = None;
            // SAFETY: `h` is a shared fence NT handle alive for `handles`.
            unsafe { d3d12.OpenSharedHandle(h.as_raw(), &mut fence) }.map_err(failed)?;
            fence.ok_or((ring::STATUS_OPEN_FAILED, 0))
        };
        let fences = Fences12 {
            written: open_fence(written_h)?,
            released: open_fence(released_h)?,
        };
        Ok(Self {
            slots,
            fences,
            direct,
            handles,
        })
    }

    pub fn is(&self, handles: &Arc<RingHandles>) -> bool {
        Arc::ptr_eq(&self.handles, handles)
    }

    pub fn header(&self) -> Header<'_> {
        self.handles.header()
    }

    pub fn fits(&self, desc: &D3D12_RESOURCE_DESC) -> bool {
        !self.handles.direct_failed.load(Ordering::Acquire)
            && shape12(desc) == (self.handles.width, self.handles.height, self.handles.format)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        surface: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
        snapshot: Option<&ID3D12Resource>,
    ) -> Pushed {
        self.handles.header().count_acquired();
        self.publish(device, d3d12, copier, surface, desc, frame, true, snapshot)
    }

    pub fn seed(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        image: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
    ) -> Pushed {
        self.publish(device, d3d12, copier, image, desc, frame, true, None)
    }

    /// The skipped picture on which motion stopped. Its acquisition is counted already.
    pub fn last(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        surface: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
    ) -> Pushed {
        self.publish(device, d3d12, copier, surface, desc, frame, true, None)
    }

    pub fn retry(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        image: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
    ) -> Pushed {
        self.publish(device, d3d12, copier, image, desc, frame, false, None)
    }

    fn check_shape(&self, desc: &D3D12_RESOURCE_DESC) -> bool {
        let header = self.handles.header();
        let (width, height, format) = shape12(desc);
        header.set_surface(width, height, format);
        if let Some(direct) = &self.direct {
            let expected = (self.handles.width, self.handles.height, self.handles.format);
            if let Some((status, detail)) = direct_shape_failure(
                expected,
                (width, height, format),
                direct.supports_source(desc),
            ) {
                self.handles.reject_direct_with(status, detail);
            }
            return !self.handles.direct_failed.load(Ordering::Acquire);
        }
        if (width, height) != (self.handles.width, self.handles.height) {
            header.set_status(ring::STATUS_SIZE_MISMATCH, 0);
            return false;
        }
        if format != self.handles.format {
            header.set_status(ring::STATUS_FORMAT_MISMATCH, format);
            return false;
        }
        true
    }

    fn device_failed(&self, device: &Direct3DDevice, d3d12: &ID3D12Device, detail: u32) -> Pushed {
        // SAFETY: plain status query on the live device.
        if unsafe { d3d12.GetDeviceRemovedReason() }.is_err() {
            device.mark_removed();
            self.header().set_status(ring::STATUS_DEVICE_LOST, 0);
            return Pushed::DeviceLost;
        }
        self.handles.reject_direct(detail);
        Pushed::Dropped
    }

    #[allow(clippy::too_many_arguments)]
    fn publish(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        surface: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
        count_drop: bool,
        snapshot: Option<&ID3D12Resource>,
    ) -> Pushed {
        if !self.check_shape(desc) {
            return Pushed::Mismatch;
        }
        let handles = self.handles.clone();
        let mut picker = handles
            .picker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let header = handles.header();
        if picker.needs_renewal() {
            header.set_status(ring::STATUS_RENEW_REQUIRED, 0);
            handles.signal();
            return Pushed::Dropped;
        }
        // SAFETY: plain read of the host-released fence opened on this device.
        let released = unsafe { self.fences.released.GetCompletedValue() };
        if released == u64::MAX {
            return self.device_failed(device, d3d12, 0);
        }
        let Some(claim) = picker.claim_fenced(&header, released) else {
            if count_drop {
                header.count_dropped();
            }
            return Pushed::Dropped;
        };
        if matches!(claim, Claim::Reclaimed(_)) {
            header.count_overwritten();
        }
        let index = claim.slot();
        let seq = picker.next_seq();
        let target = &self.slots[index];
        let pairs = [(target, surface), (snapshot.unwrap_or(target), surface)];
        let copy = copier.submit(
            &pairs[..1 + usize::from(snapshot.is_some())],
            Some((&self.fences.written, u64::from(seq))),
            self.direct.as_ref(),
        );
        match copy {
            Ok(()) => {}
            Err(CopyError::Busy) => {
                picker.abandon_fenced(&header, index, seq);
                if count_drop {
                    header.count_dropped();
                }
                return Pushed::Dropped;
            }
            Err(CopyError::Failed(e)) => {
                dbglog!("[rlvd] frame ring (D3D12): copy or written fence signal failed: {e:?}");
                picker.abandon_fenced(&header, index, seq);
                return self.device_failed(device, d3d12, e.code().0 as u32);
            }
        }
        // This ring's own kind of work: the host judges conversions apart from RGB copies.
        if let Some(run) = copier.run(self.direct.is_some()) {
            header.set_copy_run(run);
        }
        header.write_slot(index, make_meta(seq, frame));
        if !picker.publish_fenced(&header, index, seq) {
            dbglog!(
                "[rlvd] frame ring (D3D12): slot {index} changed under the driver; frame dropped"
            );
            handles.reject_direct(seq);
            if count_drop {
                header.count_dropped();
            }
            return Pushed::Dropped;
        }
        header.publish(Token {
            generation: self.handles.generation,
            seq,
            slot: index as u8,
        });
        header.set_status(ring::STATUS_STREAMING, 0);
        handles.signal();
        Pushed::Published
    }
}

// ---------------------------------------------------------------------------
// IddCx 1.10 D3D11 fallback ring (`OpenRing11`)
// ---------------------------------------------------------------------------

struct Slot11 {
    texture: ID3D11Texture2D,
    /// Keyed-mutex ring only.
    mutex: Option<IDXGIKeyedMutex>,
}

struct Fences11 {
    written: ID3D11Fence,
    released: ID3D11Fence,
    context: ID3D11DeviceContext4,
}

/// D3D11-opened ring (fenced or keyed-mutex). Field order drops D3D11 textures/fences before
/// `handles` closes the duplicated NT handles and header view.
pub struct OpenRing11 {
    slots: Vec<Slot11>,
    fences: Option<Fences11>,
    handles: Arc<RingHandles>,
}

/// Take `mutex` with `key` without waiting. `AcquireSync`'s WAIT_TIMEOUT and WAIT_ABANDONED
/// are success HRESULTs the `Result` binding would turn into `Ok`, so only `S_OK` counts.
fn try_acquire(mutex: &IDXGIKeyedMutex, key: u64) -> bool {
    // SAFETY: `mutex` is a live keyed mutex; the vtable slot takes (this, key, milliseconds).
    let hr = unsafe { (Interface::vtable(mutex).AcquireSync)(Interface::as_raw(mutex), key, 0) };
    hr.0 == 0
}

impl OpenRing11 {
    pub fn open(
        handles: Arc<RingHandles>,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
    ) -> Result<Self, OpenError> {
        if luid_key(handles.adapter) != luid_key(device.luid) {
            return Err((ring::STATUS_WRONG_ADAPTER, device.luid.LowPart));
        }
        if handles.is_direct() {
            return Err((ring::STATUS_DIRECT_UNAVAILABLE, 0));
        }
        let failed = |e: windows::core::Error| (ring::STATUS_OPEN_FAILED, e.code().0 as u32);
        let fenced = handles.fences.is_some();
        let device1: ID3D11Device1 = d3d11.cast().map_err(failed)?;
        let mut slots = Vec::with_capacity(handles.slot_count);
        for texture in &handles.textures {
            // SAFETY: `texture` is a shared NT handle transferred by the host and alive for `handles`.
            let texture: ID3D11Texture2D =
                unsafe { device1.OpenSharedResource1(texture.as_raw()) }.map_err(failed)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: `texture` is live; `desc` is a live local.
            unsafe { texture.GetDesc(&mut desc) };
            let keyed = desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 != 0;
            if (desc.Width, desc.Height, desc.Format.0 as u32)
                != (handles.width, handles.height, handles.format)
                || desc.MipLevels != 1
                || desc.ArraySize != 1
                || desc.SampleDesc.Count != 1
                || keyed == fenced
            {
                return Err((ring::STATUS_OPEN_FAILED, 0));
            }
            let mutex = if fenced {
                None
            } else {
                Some(texture.cast::<IDXGIKeyedMutex>().map_err(failed)?)
            };
            slots.push(Slot11 { texture, mutex });
        }
        let fences = match &handles.fences {
            Some((written, released)) => {
                let device5: ID3D11Device5 = d3d11.cast().map_err(failed)?;
                let open = |h: &OwnedHandle| {
                    let mut fence: Option<ID3D11Fence> = None;
                    // SAFETY: `h` is a shared fence handle alive for `handles`.
                    unsafe { device5.OpenSharedFence(h.as_raw(), &mut fence) }.map_err(failed)?;
                    fence.ok_or((ring::STATUS_OPEN_FAILED, 0))
                };
                Some(Fences11 {
                    written: open(written)?,
                    released: open(released)?,
                    context: context.cast().map_err(failed)?,
                })
            }
            None => None,
        };
        Ok(Self {
            handles,
            slots,
            fences,
        })
    }

    pub fn is(&self, handles: &Arc<RingHandles>) -> bool {
        Arc::ptr_eq(&self.handles, handles)
    }

    pub fn is_fenced(&self) -> bool {
        self.fences.is_some()
    }

    pub fn header(&self) -> Header<'_> {
        self.handles.header()
    }

    pub fn fits(&self, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        (desc.Width, desc.Height, desc.Format.0 as u32)
            == (self.handles.width, self.handles.height, self.handles.format)
    }

    pub fn push(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
    ) -> Pushed {
        self.handles.header().count_acquired();
        self.publish(device, d3d11, context, surface, desc, frame, true)
    }

    pub fn seed(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        image: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
    ) -> Pushed {
        self.publish(device, d3d11, context, image, desc, frame, true)
    }

    pub fn retry(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        image: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
    ) -> Pushed {
        self.publish(device, d3d11, context, image, desc, frame, false)
    }

    pub fn copy_newest(
        &self,
        context: &ID3D11DeviceContext,
        into: &ID3D11Texture2D,
    ) -> Option<Frame> {
        if self.is_fenced() {
            return None;
        }
        let index = self
            .handles
            .picker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .newest()?;
        let slot = &self.slots[index];
        let mutex = slot.mutex.as_ref()?;
        let key = [ring::KEY_DRIVER, ring::KEY_HOST]
            .into_iter()
            .find(|&key| try_acquire(mutex, key))?;
        let meta = self.handles.header().slot(index);
        // SAFETY: both textures live on this device with matching shape; mutex is held.
        unsafe { context.CopyResource(into, &slot.texture) };
        // SAFETY: taken above with `key` on this thread.
        let _ = unsafe { mutex.ReleaseSync(key) };
        Some(Frame {
            present_qpc: meta.present_qpc,
            acquire_qpc: meta.acquire_qpc,
            frame_number: meta.frame_number,
        })
    }

    fn check_shape(&self, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        let header = self.handles.header();
        header.set_surface(desc.Width, desc.Height, desc.Format.0 as u32);
        if (desc.Width, desc.Height) != (self.handles.width, self.handles.height) {
            header.set_status(ring::STATUS_SIZE_MISMATCH, 0);
            return false;
        }
        if desc.Format.0 as u32 != self.handles.format {
            header.set_status(ring::STATUS_FORMAT_MISMATCH, desc.Format.0 as u32);
            return false;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn publish(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
        count_drop: bool,
    ) -> Pushed {
        if !self.check_shape(desc) {
            return Pushed::Mismatch;
        }
        let handles = self.handles.clone();
        let mut picker = handles
            .picker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pushed = match &self.fences {
            Some(fences) => self.publish_fenced(
                fences,
                &mut picker,
                device,
                d3d11,
                context,
                surface,
                frame,
                count_drop,
            ),
            None => self.publish_keyed(
                &mut picker,
                device,
                d3d11,
                context,
                surface,
                frame,
                count_drop,
            ),
        };
        if pushed == Pushed::Published {
            let header = handles.header();
            header.set_status(ring::STATUS_STREAMING, 0);
            handles.signal();
        }
        pushed
    }

    fn device_failed(device: &Direct3DDevice, d3d11: &ID3D11Device, header: &Header<'_>) -> Pushed {
        // SAFETY: a plain status query on the live device.
        if unsafe { d3d11.GetDeviceRemovedReason() }.is_err() {
            device.mark_removed();
            header.set_status(ring::STATUS_DEVICE_LOST, 0);
            return Pushed::DeviceLost;
        }
        Pushed::Dropped
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_fenced(
        &self,
        fences: &Fences11,
        picker: &mut Picker,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        frame: Frame,
        count_drop: bool,
    ) -> Pushed {
        let header = self.handles.header();
        if picker.needs_renewal() {
            header.set_status(ring::STATUS_RENEW_REQUIRED, 0);
            self.handles.signal();
            return Pushed::Dropped;
        }
        // SAFETY: plain read of the fence opened on this device.
        let released = unsafe { fences.released.GetCompletedValue() };
        if released == u64::MAX {
            return Self::device_failed(device, d3d11, &header);
        }
        let Some(claim) = picker.claim_fenced(&header, released) else {
            if count_drop {
                header.count_dropped();
            }
            return Pushed::Dropped;
        };
        if matches!(claim, Claim::Reclaimed(_)) {
            header.count_overwritten();
        }
        let index = claim.slot();
        let seq = picker.next_seq();
        // SAFETY: both textures live on this device with matching shape; context is MT-protected.
        unsafe { context.CopyResource(&self.slots[index].texture, surface) };
        // SAFETY: fence and context belong to this device.
        let signalled = unsafe { fences.context.Signal(&fences.written, u64::from(seq)) };
        // SAFETY: plain flush of the multithread-protected immediate context.
        unsafe { context.Flush() };
        if let Err(e) = signalled {
            dbglog!("[rlvd] frame ring (D3D11): written fence signal failed: {e:?}");
            picker.abandon_fenced(&header, index, seq);
            return Self::device_failed(device, d3d11, &header);
        }
        header.write_slot(index, make_meta(seq, frame));
        if !picker.publish_fenced(&header, index, seq) {
            dbglog!(
                "[rlvd] frame ring (D3D11): slot {index} changed under the driver; frame dropped"
            );
            if count_drop {
                header.count_dropped();
            }
            return Pushed::Dropped;
        }
        header.publish(Token {
            generation: self.handles.generation,
            seq,
            slot: index as u8,
        });
        Pushed::Published
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_keyed(
        &self,
        picker: &mut Picker,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        frame: Frame,
        count_drop: bool,
    ) -> Pushed {
        let header = self.handles.header();
        let slots = &self.slots;
        let mutex = |s: usize| slots[s].mutex.as_ref().expect("a keyed-mutex ring's slot");
        let Some(claim) = picker.claim(|s, key| try_acquire(mutex(s), key)) else {
            if count_drop {
                header.count_dropped();
            }
            return Pushed::Dropped;
        };
        if matches!(claim, Claim::Reclaimed(_)) {
            header.count_overwritten();
        }
        let index = claim.slot();
        // SAFETY: both textures live on this device with matching shape; context is MT-protected.
        unsafe { context.CopyResource(&slots[index].texture, surface) };
        let seq = picker.next_seq();
        header.write_slot(index, make_meta(seq, frame));
        // SAFETY: this thread took the mutex in `claim`.
        let released = unsafe { mutex(index).ReleaseSync(ring::KEY_HOST) };
        // SAFETY: plain flush of the multithread-protected immediate context.
        unsafe { context.Flush() };
        if let Err(e) = released {
            dbglog!("[rlvd] frame ring (D3D11): ReleaseSync failed: {e:?}");
            return Self::device_failed(device, d3d11, &header);
        }
        picker.published(index, seq);
        header.publish(Token {
            generation: self.handles.generation,
            seq,
            slot: index as u8,
        });
        Pushed::Published
    }
}

/// Classify why a D3D12 swap-chain surface cannot feed a direct-conversion ring so
/// resolution or HDR toggles report `STATUS_SIZE_MISMATCH` / `STATUS_FORMAT_MISMATCH`
/// (`Why::Changed`) instead of a generic refusal (`STATUS_DIRECT_UNAVAILABLE`).
fn direct_shape_failure(
    expected: (u32, u32, u32),
    actual: (u32, u32, u32),
    supports_source: bool,
) -> Option<(u32, u32)> {
    if (actual.0, actual.1) != (expected.0, expected.1) {
        Some((ring::STATUS_SIZE_MISMATCH, 0))
    } else if actual.2 != expected.2 {
        Some((ring::STATUS_FORMAT_MISMATCH, actual.2))
    } else if !supports_source {
        Some((ring::STATUS_DIRECT_UNAVAILABLE, actual.2))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::direct_shape_failure;
    use rubylight_vdisplay_proto::ring;

    #[test]
    fn direct_shape_failure_distinguishes_reshape_from_refusal() {
        let expected = (1920, 1080, ring::FORMAT_BGRA8);
        assert_eq!(direct_shape_failure(expected, expected, true), None);
        assert_eq!(
            direct_shape_failure(expected, (2560, 1440, ring::FORMAT_BGRA8), false),
            Some((ring::STATUS_SIZE_MISMATCH, 0))
        );
        assert_eq!(
            direct_shape_failure(expected, (1920, 1080, ring::FORMAT_RGBA16F), false),
            Some((ring::STATUS_FORMAT_MISMATCH, ring::FORMAT_RGBA16F))
        );
        assert_eq!(
            direct_shape_failure(expected, expected, false),
            Some((ring::STATUS_DIRECT_UNAVAILABLE, ring::FORMAT_BGRA8))
        );
    }
}
