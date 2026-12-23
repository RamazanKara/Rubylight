//! The stand-in runtime's side of pictures on the graphics card: it asks the allocator for each
//! texture, checks it against Intel's rules for encoder input, and reads it on a thread of its own.

use super::*;
use std::cell::{Cell, RefCell};
use windows::Win32::Graphics::{
    Direct3D11::*,
    Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010},
};

/// A picture as the runtime found it: both planes at the coded size, without padding between rows.
#[derive(Clone, PartialEq)]
pub(in crate::qsv) struct Seen {
    pub memory: Memory,
    /// Which input it was, to tell one from another.
    pub input: usize,
    /// The part of it that is shown.
    pub shown: (usize, usize),
    pub row_bytes: usize,
    pub rows: usize,
    pub bytes: Vec<u8>,
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Plain) };
    static API: Cell<Api> = const { Cell::new(Api::Vpl) };
    static OPENED: RefCell<Vec<Memory>> = const { RefCell::new(Vec::new()) };
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::qsv) enum Api {
    Vpl,
    /// Media SDK 1.28.
    Sdk28,
    /// Media SDK 1.13, the oldest one taken: no `MemType`.
    Sdk13,
    /// A runtime without `MFXVideoCORE_SetFrameAllocator`.
    NoAllocator,
}

/// How the runtimes opened by this thread behave from now on.
pub(in crate::qsv) fn behave(mode: Mode, api: Api) {
    MODE.set(mode);
    API.set(api);
    OPENED.take();
    SEEN.take();
    stream::made();
}
/// The sessions this thread opened or tried to, by how they wanted their pictures.
pub(in crate::qsv) fn opened() -> Vec<Memory> {
    OPENED.with_borrow(Clone::clone)
}
/// The pictures read since the last call.
pub(in crate::qsv) fn seen() -> Vec<Seen> {
    SEEN.take()
}

/// [`Session::open`] with the stand-in.
pub(in crate::qsv) fn open(
    coded: &Negotiated,
    bitrate_kbps: u32,
    device: &Device,
    stream_preset: &'static str,
    refused: Refused,
) -> Result<Session> {
    card_then_main(refused, |refused| {
        let memory = match refused {
            Some(_) => Memory::Main,
            None => Memory::Card,
        };
        OPENED.with_borrow_mut(|opened| opened.push(memory));
        let mut runtime = runtime()?;
        match API.get() {
            Api::Vpl => {}
            Api::NoAllocator => runtime.set_allocator = None,
            api => {
                runtime.initialize = None;
                runtime.init_legacy = Some(legacy_init);
                runtime.query_version = if api == Api::Sdk28 {
                    legacy_version
                } else {
                    legacy_version_1_13
                };
            }
        }
        let mut session = Session::start(runtime, Path::new("stand-in"), 1, coded)?;
        session.stream_preset = stream_preset;
        // SAFETY: init constructed this session from a live Driver.
        unsafe { (*session.raw.cast::<Driver>()).mode = MODE.get() };
        session
            .api
            .set_device(session.raw, device.device.as_raw())?;
        session.set_up(device, bitrate_kbps, refused)?;
        Ok(session)
    })
}

/// The reconstructed pictures Init asks the allocator for.
pub(super) unsafe fn allocate_own(driver: &mut Driver) -> mfxStatus {
    // SAFETY: C structures of numbers and pointers. The allocator is the live one of the session.
    unsafe {
        let mut request: mfxFrameAllocRequest = zeroed();
        request.Info = driver.params.__bindgen_anon_1.mfx.FrameInfo;
        request.Type = (MFX_MEMTYPE_FROM_ENCODE
            | MFX_MEMTYPE_INTERNAL_FRAME
            | MFX_MEMTYPE_VIDEO_MEMORY_PROCESSOR_TARGET) as u16;
        request.NumFrameMin = 2;
        request.NumFrameSuggested = 3;
        let allocator = &*driver.allocator;
        let mut response = zeroed();
        // A kind of frame it cannot make is refused, and the runtime makes it itself.
        let mut other = request;
        other.Info.FourCC = u32::from_le_bytes(*b"P8  ");
        if allocator.Alloc.unwrap()(allocator.pthis, &mut other, &mut response)
            != mfxStatus_MFX_ERR_UNSUPPORTED
        {
            return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
        }
        let status = allocator.Alloc.unwrap()(allocator.pthis, &mut request, &mut response);
        if status != OK {
            return status;
        }
        let names = std::slice::from_raw_parts(response.mids, response.NumFrameActual.into());
        for name in names {
            let mut pair: mfxHDLPair = zeroed();
            let out = (&raw mut pair).cast();
            if allocator.GetHDL.unwrap()(allocator.pthis, *name, out) != OK || pair.first.is_null()
            {
                return mfxStatus_MFX_ERR_INVALID_HANDLE;
            }
        }
        driver.own = Some(response);
        OK
    }
}

pub(super) unsafe fn free_own(driver: &mut Driver) {
    if let Some(mut response) = driver.own.take() {
        // SAFETY: the allocator outlives the session and gets its own answer back.
        let freed = unsafe {
            let allocator = &*driver.allocator;
            let name = *response.mids;
            let mut pair: mfxHDLPair = zeroed();
            let free = allocator.Free.unwrap()(allocator.pthis, &mut response);
            let gone = allocator.GetHDL.unwrap()(allocator.pthis, name, (&raw mut pair).cast());
            free == OK && gone == mfxStatus_MFX_ERR_INVALID_HANDLE
        };
        assert!(freed, "the frames of a closed encoder are let go");
    }
}

/// What EncodeFrameAsync does with its input.
pub(super) unsafe fn read(driver: &mut Driver, surface: *mut mfxFrameSurface1) -> mfxStatus {
    // SAFETY: the caller's surface is live until the encoder is closed.
    let input = unsafe { &mut *surface };
    if input.Data.Locked != 0 {
        return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
    }
    // SAFETY: the encoder was set up with the geometry member.
    let size = unsafe { input.Info.__bindgen_anon_1.__bindgen_anon_1 };
    let samples = if input.Info.FourCC == u32::from_le_bytes(*b"P010") {
        2
    } else {
        1
    };
    let row_bytes = usize::from(size.Width) * samples;
    let rows = usize::from(size.Height) * 3 / 2;
    // SAFETY: only one of these members is ever set, and null is valid for each.
    let pixels = unsafe { input.Data.__bindgen_anon_3.Y };
    let (memory, bytes) = if on_card(&driver.params) {
        match driver.mode {
            Mode::CardAtPicture => return mfxStatus_MFX_ERR_LOCK_MEMORY,
            Mode::CardLater if driver.submissions == 3 => return mfxStatus_MFX_ERR_DEVICE_FAILED,
            Mode::CardNotRead => return OK,
            _ => {}
        }
        if !pixels.is_null() || input.Data.MemId.is_null() || input.Data.MemType != 0 {
            return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
        }
        let (allocator, name) = (
            driver.allocator.expose_provenance(),
            input.Data.MemId.addr(),
        );
        let device = driver.device.addr();
        let size = (size.Width.into(), size.Height.into());
        // The real runtime works on threads of its own.
        let read = std::thread::spawn(move || {
            // SAFETY: the submitting thread waits below, so everything named here stays alive.
            unsafe { texture(allocator, name, device, size, row_bytes, rows) }
        });
        match read.join().expect("the runtime's thread") {
            Ok(bytes) => (Memory::Card, bytes),
            Err(error) => {
                eprintln!("stand-in runtime: {error:#}");
                return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
            }
        }
    } else {
        if pixels.is_null() {
            return mfxStatus_MFX_ERR_NULL_PTR;
        }
        // SAFETY: the pitch member is set, and both planes have every coded row at that pitch.
        let bytes = unsafe {
            let pitch = usize::from(input.Data.__bindgen_anon_2.Pitch);
            let chroma = input.Data.__bindgen_anon_4.UV;
            let row = |plane: *const u8, row| {
                std::slice::from_raw_parts(plane.add(row * pitch), row_bytes).to_vec()
            };
            let luma = usize::from(size.Height);
            (0..luma)
                .flat_map(|y| row(pixels, y))
                .chain((0..luma / 2).flat_map(|y| row(chroma, y)))
                .collect()
        };
        (Memory::Main, bytes)
    };
    SEEN.with_borrow_mut(|seen| {
        seen.push(Seen {
            memory,
            input: surface.addr(),
            shown: (size.CropW.into(), size.CropH.into()),
            row_bytes,
            rows,
            bytes,
        });
    });
    if matches!(driver.mode, Mode::HoldsInput | Mode::IgnoresReference) {
        input.Data.Locked = 1;
        driver.held.push(surface);
        if driver.held.len() > 2 {
            // SAFETY: every held surface is live until the encoder is closed.
            unsafe { (*driver.held.remove(0)).Data.Locked = 0 };
        }
    }
    OK
}

/// The texture named `name`, checked against Intel's rules, and its content.
unsafe fn texture(
    allocator: usize,
    name: usize,
    device: usize,
    size: (u32, u32),
    row_bytes: usize,
    rows: usize,
) -> Result<Vec<u8>> {
    // SAFETY: as the caller guarantees: a live allocator, a name of its own and the session's
    // device. Everything mapped is read before Unmap, under the context's lock.
    unsafe {
        let allocator = &*ptr::with_exposed_provenance::<mfxFrameAllocator>(allocator);
        let name = ptr::without_provenance_mut(name);
        let mut data: mfxFrameData = zeroed();
        ensure!(
            allocator.Lock.unwrap()(allocator.pthis, name, &mut data) != OK,
            "a texture has no address in main memory"
        );
        let mut pair: mfxHDLPair = zeroed();
        let status = allocator.GetHDL.unwrap()(allocator.pthis, name, (&raw mut pair).cast());
        ensure!(status == OK && pair.second.is_null(), "GetHDL: {status}");
        let texture = ID3D11Texture2D::from_raw_borrowed(&pair.first).context("no texture")?;
        let owner = texture.GetDevice()?;
        ensure!(owner.as_raw().addr() == device, "another device's texture");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        ensure!((desc.Width, desc.Height) == size, "{desc:?} for {size:?}");
        ensure!(size.0.is_multiple_of(16) && size.1.is_multiple_of(16));
        ensure!(
            desc.Format
                == if row_bytes == size.0 as usize {
                    DXGI_FORMAT_NV12
                } else {
                    DXGI_FORMAT_P010
                }
        );
        ensure!((desc.ArraySize, desc.MipLevels, desc.Usage) == (1, 1, D3D11_USAGE_DEFAULT));
        let flags = [
            D3D11_BIND_DECODER.0 as u32,
            D3D11_BIND_RENDER_TARGET.0 as u32,
        ];
        ensure!(
            flags.contains(&desc.BindFlags),
            "bound as {:#x}",
            desc.BindFlags
        );
        let context = owner.GetImmediateContext()?;
        let shared: ID3D11Multithread = context.cast()?;
        ensure!(shared.GetMultithreadProtected().as_bool(), "not protected");

        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        owner.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.context("no staging texture")?;
        shared.Enter();
        context.CopyResource(&staging, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let result = context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped));
        let mut bytes = Vec::with_capacity(row_bytes * rows);
        if result.is_ok() {
            for y in 0..rows {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                bytes.extend_from_slice(std::slice::from_raw_parts(row, row_bytes));
            }
            context.Unmap(&staging, 0);
        }
        shared.Leave();
        result?;
        Ok(bytes)
    }
}
