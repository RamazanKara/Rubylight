//! Pictures that stay on the graphics card: the textures Quick Sync reads, and the frame allocator
//! through which its runtime asks for them.
//!
//! Intel's rules for input in video memory: single NV12 or P010 textures of the coded size, bound
//! as a decoder or render target, on a multithread-protected device, named by an allocator that is
//! set once, right after the session is made. The runtime never gets a pointer to pixels here.

use anyhow::{Context, Result, ensure};
use butterpollo_win_abi::qsv::*;
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::zeroed,
    ptr,
    sync::{Mutex, PoisonError},
};
use windows::{
    Win32::Graphics::{
        Direct3D11::*,
        Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC},
    },
    core::Interface,
};

/// More frames than any encoder asks for at once.
const MAX_REQUEST: u16 = 64;

/// The allocator of one session. It must outlive the session, which keeps pointers into it.
pub(super) struct Frames(Box<Shared>);

struct Shared {
    /// What the runtime gets. Its `pthis` is this structure.
    allocator: mfxFrameAllocator,
    device: ID3D11Device,
    held: Mutex<Held>,
}

/// The runtime calls in from threads of its own.
#[derive(Default)]
struct Held {
    last: usize,
    textures: HashMap<usize, Texture>,
    /// The lists of names given out by `Alloc`, until `Free`.
    lists: Vec<Box<[mfxMemId]>>,
}

struct Texture {
    texture: ID3D11Texture2D,
    /// The runtime asked for it.
    asked: bool,
}

impl Held {
    fn keep(&mut self, texture: ID3D11Texture2D) -> mfxMemId {
        self.last += 1;
        let asked = false;
        self.textures.insert(self.last, Texture { texture, asked });
        ptr::without_provenance_mut(self.last)
    }
}

impl Frames {
    pub(super) fn new(device: &ID3D11Device) -> Self {
        let mut shared = Box::new(Shared {
            // SAFETY: a C structure of pointers and reserved words; the callbacks are set below.
            allocator: unsafe { zeroed() },
            device: device.clone(),
            held: Mutex::default(),
        });
        shared.allocator.pthis = (&raw const *shared).cast_mut().cast();
        shared.allocator.Alloc = Some(alloc);
        shared.allocator.Lock = Some(lock);
        shared.allocator.Unlock = Some(unlock);
        shared.allocator.GetHDL = Some(handle);
        shared.allocator.Free = Some(free);
        Self(shared)
    }

    pub(super) fn allocator(&mut self) -> *mut mfxFrameAllocator {
        &raw mut self.0.allocator
    }

    /// A black texture for one picture of the encoder's coded size, and its name for the runtime.
    pub(super) fn picture(&self, info: &mfxFrameInfo) -> Result<(mfxMemId, ID3D11Texture2D)> {
        let texture = texture(&self.0.device, info, D3D11_BIND_RENDER_TARGET, true)?;
        let mut held = self.0.held.lock().unwrap_or_else(PoisonError::into_inner);
        Ok((held.keep(texture.clone()), texture))
    }

    /// Whether the runtime ever asked for the texture `id`. One that encoded a picture without
    /// asking did not read it.
    pub(super) fn asked(&self, id: mfxMemId) -> bool {
        let held = self.0.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.textures.get(&id.addr()).is_some_and(|t| t.asked)
    }
}

fn texture(
    device: &ID3D11Device,
    info: &mfxFrameInfo,
    bind: D3D11_BIND_FLAG,
    black: bool,
) -> Result<ID3D11Texture2D> {
    let format = format(info.FourCC).context("Quick Sync asked for an unknown picture format")?;
    // SAFETY: video frames use the geometry member of the union.
    let size = unsafe { info.__bindgen_anon_1.__bindgen_anon_1 };
    ensure!(
        size.Width > 0 && size.Height > 0,
        "Quick Sync asked for an empty picture"
    );
    let desc = D3D11_TEXTURE2D_DESC {
        Width: u32::from(size.Width),
        Height: u32::from(size.Height),
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    // The rows and columns beyond the picture are coded too, and D3D11 promises no content.
    let pitch = desc.Width as usize * if format == DXGI_FORMAT_P010 { 2 } else { 1 };
    let zeros = black.then(|| vec![0u8; pitch * desc.Height as usize * 3 / 2]);
    let content = zeros.as_ref().map(|zeros| D3D11_SUBRESOURCE_DATA {
        pSysMem: zeros.as_ptr().cast(),
        SysMemPitch: pitch as u32,
        SysMemSlicePitch: zeros.len() as u32,
    });
    let mut made = None;
    // SAFETY: the device is live; the description, the out-pointer and the first content, both
    // planes of it, outlive the call.
    unsafe {
        device.CreateTexture2D(&desc, content.as_ref().map(ptr::from_ref), Some(&mut made))?;
    }
    made.context("D3D11 returned no Quick Sync picture")
}

fn format(fourcc: u32) -> Option<DXGI_FORMAT> {
    match fourcc.to_le_bytes() {
        [b'N', b'V', b'1', b'2'] => Some(DXGI_FORMAT_NV12),
        [b'P', b'0', b'1', b'0'] => Some(DXGI_FORMAT_P010),
        _ => None,
    }
}

/// # Safety
/// `this` is null or the `pthis` of an allocator whose [`Frames`] is alive.
unsafe fn shared<'a>(this: mfxHDL) -> Option<&'a Shared> {
    // SAFETY: as the caller guarantees. Everything behind it that changes is in a mutex.
    unsafe { this.cast::<Shared>().as_ref() }
}

/// Frames the runtime wants beside the pictures it is given. It makes those of a kind refused here
/// itself.
unsafe extern "C" fn alloc(
    this: mfxHDL,
    request: *mut mfxFrameAllocRequest,
    response: *mut mfxFrameAllocResponse,
) -> mfxStatus {
    // SAFETY: the runtime passes the allocator back and structures that live for this call.
    let (Some(shared), Some(request), Some(response)) =
        (unsafe { (shared(this), request.as_ref(), response.as_mut()) })
    else {
        return mfxStatus_MFX_ERR_NULL_PTR;
    };
    let kind = u32::from(request.Type);
    let wants = |flag: u32| kind & flag != 0;
    let bind = if wants(MFX_MEMTYPE_VIDEO_MEMORY_PROCESSOR_TARGET) {
        D3D11_BIND_RENDER_TARGET
    } else if wants(MFX_MEMTYPE_VIDEO_MEMORY_DECODER_TARGET) {
        D3D11_BIND_DECODER
    } else {
        return mfxStatus_MFX_ERR_UNSUPPORTED;
    };
    let count = request.NumFrameSuggested.max(request.NumFrameMin);
    if format(request.Info.FourCC).is_none() || !(1..=MAX_REQUEST).contains(&count) {
        return mfxStatus_MFX_ERR_UNSUPPORTED;
    }
    let made: Result<Vec<_>> = (0..count)
        .map(|_| texture(&shared.device, &request.Info, bind, false))
        .collect();
    let textures = match made {
        Ok(textures) => textures,
        Err(error) => {
            tracing::debug!(error = %format!("{error:#}"), kind, "Quick Sync's own frames");
            return mfxStatus_MFX_ERR_MEMORY_ALLOC;
        }
    };
    let mut held = shared.held.lock().unwrap_or_else(PoisonError::into_inner);
    let mut names: Box<[mfxMemId]> = textures.into_iter().map(|t| held.keep(t)).collect();
    response.AllocId = {
        // SAFETY: both members of the union are the same number.
        unsafe { request.__bindgen_anon_1.AllocId }
    };
    response.mids = names.as_mut_ptr();
    response.NumFrameActual = count;
    held.lists.push(names);
    OK
}

/// No picture here has an address in main memory.
unsafe extern "C" fn lock(_: mfxHDL, _: mfxMemId, _: *mut mfxFrameData) -> mfxStatus {
    mfxStatus_MFX_ERR_LOCK_MEMORY
}

unsafe extern "C" fn unlock(_: mfxHDL, _: mfxMemId, _: *mut mfxFrameData) -> mfxStatus {
    OK
}

/// A texture and its place in an array of textures, always the first: each has one of its own.
unsafe extern "C" fn handle(this: mfxHDL, id: mfxMemId, out: *mut mfxHDL) -> mfxStatus {
    // SAFETY: the runtime passes the allocator back.
    let Some(shared) = (unsafe { shared(this) }) else {
        return mfxStatus_MFX_ERR_NULL_PTR;
    };
    if out.is_null() {
        return mfxStatus_MFX_ERR_NULL_PTR;
    }
    let mut held = shared.held.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(entry) = held.textures.get_mut(&id.addr()) else {
        return mfxStatus_MFX_ERR_INVALID_HANDLE;
    };
    entry.asked = true;
    let pair = mfxHDLPair {
        first: entry.texture.as_raw(),
        second: ptr::null_mut::<c_void>(),
    };
    // SAFETY: with D3D11 the runtime passes room for a pair. The texture stays alive in `held`.
    unsafe { out.cast::<mfxHDLPair>().write_unaligned(pair) };
    OK
}

unsafe extern "C" fn free(this: mfxHDL, response: *mut mfxFrameAllocResponse) -> mfxStatus {
    // SAFETY: the runtime passes the allocator back and a structure that lives for this call.
    let (Some(shared), Some(response)) = (unsafe { (shared(this), response.as_ref()) }) else {
        return mfxStatus_MFX_ERR_NULL_PTR;
    };
    let mut held = shared.held.lock().unwrap_or_else(PoisonError::into_inner);
    let list = held
        .lists
        .iter()
        .position(|list| ptr::eq(list.as_ptr(), response.mids));
    if let Some(list) = list {
        for id in held.lists.swap_remove(list) {
            held.textures.remove(&id.addr());
        }
    }
    OK
}

const OK: mfxStatus = mfxStatus_MFX_ERR_NONE;
