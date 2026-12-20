//! NVENC encoding of BGRx frames held in CUDA memory, for H.264 and HEVC.
//!
//! Adapted on 2026-12-19 from `rust/windows/graphics/src/nvenc/` of Rubylight, by RamazanKara
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only. Checked against
//! `rust/windows/abi/include/nvEncodeAPI.h` (API 13.0).

use anyhow::{Context, Result, bail, ensure};
use butterpollo_media_policy::rtsp::Negotiated;
use libloading::Library;
use std::{
    ffi::{CStr, c_void},
    ptr,
    sync::Arc,
};

#[expect(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    clippy::all,
    reason = "generated from NVIDIA's header"
)]
mod abi {
    include!(concat!(env!("OUT_DIR"), "/nvenc.rs"));
    include!(concat!(env!("OUT_DIR"), "/nvenc_guids.rs"));
}
#[expect(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports,
    reason = "generated from the CUDA header"
)]
mod cuda {
    include!(concat!(env!("OUT_DIR"), "/cuda.rs"));
}
use abi::*;

mod mapped;
mod scaler;
pub(crate) use mapped::{Mapped, Memory};
pub(crate) use scaler::Scaler;

/// `NVENCAPI_VERSION`: 13.0.
const API: u32 = 13;

/// `NVENCAPI_STRUCT_VERSION`.
const fn version(structure: u32) -> u32 {
    API | structure << 16 | 0x7 << 28
}

/// A structure version with the header's extra top bit.
const fn extended(structure: u32) -> u32 {
    version(structure) | 1 << 31
}

/// Bytes of one BGRx pixel, which NVENC calls ARGB after its order in a word.
const PIXEL: usize = 4;

/// Frames kept for references, so a lost one can be replaced without a whole new picture.
const REFERENCES: u32 = 5;

/// One loaded driver function; the header types them as optional.
fn function<T: Copy>(library: &Library, name: &str) -> Result<T> {
    // SAFETY: Each caller names a driver function together with its type from the header.
    let symbol = unsafe { library.get::<T>(name.as_bytes()) };
    symbol
        .map(|symbol| *symbol)
        .with_context(|| format!("the NVIDIA driver has no {name}"))
}

fn check_cuda(result: cuda::CUresult, step: &str) -> Result<()> {
    ensure!(result == 0, "CUDA could not {step} (error {result})");
    Ok(())
}

/// A CUDA context on the first GPU.
pub(crate) struct Cuda {
    context: cuda::CUcontext,
    push: cuda::tcuCtxPushCurrent_v2,
    pop: cuda::tcuCtxPopCurrent_v2,
    destroy: cuda::tcuCtxDestroy_v2,
    allocate: cuda::tcuMemAllocPitch_v2,
    free: cuda::tcuMemFree_v2,
    copy: cuda::tcuMemcpy2D_v2,
    /// Declared last: the functions above live in it.
    _library: Library,
}
// SAFETY: A CUDA context may be used from any thread that makes it current first, which every use
// here does with `Cuda::current`.
unsafe impl Send for Cuda {}
// SAFETY: As above; the driver synchronizes calls on one context itself.
unsafe impl Sync for Cuda {}

/// Keeps a context current on this thread.
struct Current<'a>(&'a Cuda);
impl Drop for Current<'_> {
    fn drop(&mut self) {
        let mut previous = ptr::null_mut();
        if let Some(pop) = self.0.pop {
            // SAFETY: Pops the context pushed on this thread when this guard was made.
            unsafe { pop(&raw mut previous) };
        }
    }
}

impl Cuda {
    pub(crate) fn open() -> Result<Arc<Self>> {
        // SAFETY: Loads the installed NVIDIA driver's own library.
        let library = unsafe { Library::new("libcuda.so.1") }
            .context("the NVIDIA driver's CUDA library is not installed")?;
        let init: cuda::tcuInit = function(&library, "cuInit")?;
        let device: cuda::tcuDeviceGet = function(&library, "cuDeviceGet")?;
        let create: cuda::tcuCtxCreate_v2 = function(&library, "cuCtxCreate_v2")?;
        let (init, device, create) = (
            init.context("cuInit is missing")?,
            device.context("cuDeviceGet is missing")?,
            create.context("cuCtxCreate is missing")?,
        );
        let mut this = Self {
            context: ptr::null_mut(),
            push: function(&library, "cuCtxPushCurrent_v2")?,
            pop: function(&library, "cuCtxPopCurrent_v2")?,
            destroy: function(&library, "cuCtxDestroy_v2")?,
            allocate: function(&library, "cuMemAllocPitch_v2")?,
            free: function(&library, "cuMemFree_v2")?,
            copy: function(&library, "cuMemcpy2D_v2")?,
            _library: library,
        };
        let mut number = 0;
        // SAFETY: Called in CUDA's documented order with valid places for the results.
        unsafe {
            check_cuda(init(0), "start")?;
            check_cuda(device(&raw mut number, 0), "find the GPU")?;
            check_cuda(create(&raw mut this.context, 0, number), "open the GPU")?;
            // Creating also makes it current here; `current` does that only where needed.
            let mut created = ptr::null_mut();
            if let Some(pop) = this.pop {
                check_cuda(pop(&raw mut created), "release the context")?;
            }
        }
        Ok(Arc::new(this))
    }

    fn current(&self) -> Result<Current<'_>> {
        let push = self.push.context("cuCtxPushCurrent is missing")?;
        // SAFETY: `context` lives as long as `self`.
        check_cuda(unsafe { push(self.context) }, "use the GPU")?;
        Ok(Current(self))
    }
}

impl Drop for Cuda {
    fn drop(&mut self) {
        if let (Some(destroy), false) = (self.destroy, self.context.is_null()) {
            // SAFETY: Surfaces and encoders hold an `Arc` of this, so nothing uses it any more.
            unsafe { destroy(self.context) };
        }
    }
}

/// One BGRx frame in video memory.
pub(crate) struct Surface {
    cuda: Arc<Cuda>,
    memory: cuda::CUdeviceptr,
    pitch: usize,
    width: usize,
    height: usize,
}

impl Surface {
    pub(crate) fn new(cuda: &Arc<Cuda>, width: u32, height: u32) -> Result<Self> {
        let (width, height) = (width as usize, height as usize);
        let allocate = cuda.allocate.context("cuMemAllocPitch is missing")?;
        let (mut memory, mut pitch) = (0, 0);
        let current = cuda.current()?;
        // SAFETY: The context is current, and both results are written to locals.
        let result =
            unsafe { allocate(&raw mut memory, &raw mut pitch, width * PIXEL, height, 16) };
        check_cuda(result, "reserve video memory")?;
        drop(current);
        Ok(Self {
            cuda: cuda.clone(),
            memory,
            pitch,
            width,
            height,
        })
    }

    /// Copies a frame whose rows are `stride` bytes apart.
    pub(crate) fn upload(&self, frame: &[u8], stride: usize) -> Result<()> {
        let (row, rows) = (self.width * PIXEL, self.height);
        ensure!(
            stride >= row && frame.len() >= stride * (rows - 1) + row,
            "a captured frame is smaller than its size says"
        );
        let copy = self.cuda.copy.context("cuMemcpy2D is missing")?;
        let plan = cuda::CUDA_MEMCPY2D {
            srcMemoryType: cuda::CUmemorytype_enum_CU_MEMORYTYPE_HOST,
            srcHost: frame.as_ptr().cast(),
            srcPitch: stride,
            dstMemoryType: cuda::CUmemorytype_enum_CU_MEMORYTYPE_DEVICE,
            dstDevice: self.memory,
            dstPitch: self.pitch,
            WidthInBytes: row,
            Height: rows,
            ..Default::default()
        };
        let _current = self.cuda.current()?;
        // SAFETY: The check above keeps the copy inside `frame`, and `new` reserved `rows` rows.
        check_cuda(unsafe { copy(&raw const plan) }, "copy a frame")
    }

    /// Copies the frame back into `frame`, without gaps between its rows.
    pub(crate) fn download(&self, frame: &mut Vec<u8>) -> Result<()> {
        let row = self.width * PIXEL;
        frame.resize(row * self.height, 0);
        let copy = self.cuda.copy.context("cuMemcpy2D is missing")?;
        let plan = cuda::CUDA_MEMCPY2D {
            srcMemoryType: cuda::CUmemorytype_enum_CU_MEMORYTYPE_DEVICE,
            srcDevice: self.memory,
            srcPitch: self.pitch,
            dstMemoryType: cuda::CUmemorytype_enum_CU_MEMORYTYPE_HOST,
            dstHost: frame.as_mut_ptr().cast(),
            dstPitch: row,
            WidthInBytes: row,
            Height: self.height,
            ..Default::default()
        };
        let _current = self.cuda.current()?;
        // SAFETY: `frame` was just made as large as the copy, and `new` reserved its source.
        check_cuda(unsafe { copy(&raw const plan) }, "copy a frame back")
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let (Ok(_current), Some(free)) = (self.cuda.current(), self.cuda.free) {
            // SAFETY: `memory` came from `cuMemAllocPitch`, and encoders using it hold an `Arc`.
            unsafe { free(self.memory) };
        }
    }
}

/// What the encoder should make of the next frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Picture {
    Next,
    /// A picture that needs no earlier one.
    Whole,
}

/// One encoded frame.
pub(crate) struct Encoded {
    pub(crate) data: Vec<u8>,
    pub(crate) whole: bool,
}

/// An NVENC session and the surfaces it reads.
pub(crate) struct Encoder {
    api: NV_ENCODE_API_FUNCTION_LIST,
    session: *mut c_void,
    output: NV_ENC_OUTPUT_PTR,
    inputs: Vec<(Arc<Surface>, NV_ENC_REGISTERED_PTR)>,
    width: u32,
    height: u32,
    can_invalidate: bool,
    cuda: Arc<Cuda>,
    /// Declared last: the functions in `api` live in it.
    _library: Library,
}

macro_rules! call {
    ($this:expr, $function:ident, $($argument:expr),*) => {{
        let function = $this
            .api
            .$function
            .context(concat!("the NVIDIA driver has no ", stringify!($function)))?;
        // SAFETY: The session is open, and the arguments are valid for the call as the header
        // describes: initialized structures with their version set, alive until it returns.
        let status = unsafe { function($this.session, $($argument),*) };
        $this.check(status, stringify!($function))
    }};
}

impl Encoder {
    pub(crate) fn new(
        cuda: &Arc<Cuda>,
        stream: &Negotiated,
        surfaces: &[Arc<Surface>],
    ) -> Result<Self> {
        // SAFETY: Loads the installed NVIDIA driver's own library.
        let library = unsafe { Library::new("libnvidia-encode.so.1") }
            .context("the NVIDIA driver's encoder library is not installed")?;
        type Create = unsafe extern "C" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS;
        let create: Create = function(&library, "NvEncodeAPICreateInstance")?;
        let mut api = NV_ENCODE_API_FUNCTION_LIST {
            version: version(2),
            ..Default::default()
        };
        // SAFETY: Fills the function table, whose version is set.
        let status = unsafe { create(&raw mut api) };
        ensure!(
            status == _NVENCSTATUS_NV_ENC_SUCCESS,
            "the NVIDIA driver is too old for this encoder (error {status})"
        );
        let mut this = Self {
            api,
            session: ptr::null_mut(),
            output: ptr::null_mut(),
            inputs: Vec::new(),
            width: stream.width,
            height: stream.height,
            can_invalidate: false,
            cuda: cuda.clone(),
            _library: library,
        };
        let cuda = cuda.clone();
        let _current = cuda.current()?;
        this.open(stream)?;
        for surface in surfaces {
            this.register(surface)?;
        }
        Ok(this)
    }

    fn check(&self, status: NVENCSTATUS, step: &str) -> Result<()> {
        if status == _NVENCSTATUS_NV_ENC_SUCCESS {
            return Ok(());
        }
        let mut detail = String::new();
        if let (Some(last), false) = (self.api.nvEncGetLastErrorString, self.session.is_null()) {
            // SAFETY: The session is open; the driver returns a string it keeps, or null.
            let text = unsafe { last(self.session) };
            if !text.is_null() {
                // SAFETY: Not null, and the driver ends its strings with a zero byte.
                detail = unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned();
            }
        }
        bail!("{step} failed (error {status}) {detail}")
    }

    fn capability(&self, codec: GUID, which: NV_ENC_CAPS) -> Result<i32> {
        let mut query = NV_ENC_CAPS_PARAM {
            version: version(1),
            capsToQuery: which,
            ..Default::default()
        };
        let mut value = 0;
        call!(
            self,
            nvEncGetEncodeCaps,
            codec,
            &raw mut query,
            &raw mut value
        )?;
        Ok(value)
    }

    fn open(&mut self, stream: &Negotiated) -> Result<()> {
        let open = self
            .api
            .nvEncOpenEncodeSessionEx
            .context("the NVIDIA driver can't open an encoder")?;
        let mut parameters = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
            version: version(1),
            deviceType: _NV_ENC_DEVICE_TYPE_NV_ENC_DEVICE_TYPE_CUDA,
            device: self.cuda.context.cast(),
            apiVersion: API,
            ..Default::default()
        };
        // SAFETY: The parameters name a live CUDA context, and the session goes to our field.
        let status = unsafe { open(&raw mut parameters, &raw mut self.session) };
        self.check(status, "opening the NVIDIA encoder")?;

        let hevc = stream.codec == 1;
        let codec = if hevc {
            NV_ENC_CODEC_HEVC_GUID
        } else {
            NV_ENC_CODEC_H264_GUID
        };
        let limit = |which| {
            self.capability(codec, which)
                .map(|value| u32::try_from(value).unwrap_or_default())
        };
        let (width, height) = (
            limit(_NV_ENC_CAPS_NV_ENC_CAPS_WIDTH_MAX)?,
            limit(_NV_ENC_CAPS_NV_ENC_CAPS_HEIGHT_MAX)?,
        );
        ensure!(
            stream.width <= width && stream.height <= height,
            "this GPU encodes this codec up to {width}x{height} only"
        );
        let references = if limit(_NV_ENC_CAPS_NV_ENC_CAPS_SUPPORT_MULTIPLE_REF_FRAMES)? > 0 {
            match stream.references {
                0 => REFERENCES,
                asked => asked.min(REFERENCES),
            }
        } else {
            1
        };
        let can_invalidate =
            references > 1 && limit(_NV_ENC_CAPS_NV_ENC_CAPS_SUPPORT_REF_PIC_INVALIDATION)? > 0;
        let custom_vbv = limit(_NV_ENC_CAPS_NV_ENC_CAPS_SUPPORT_CUSTOM_VBV_BUF_SIZE)? > 0;

        self.can_invalidate = can_invalidate;

        let mut preset = NV_ENC_PRESET_CONFIG {
            version: extended(5),
            presetCfg: NV_ENC_CONFIG {
                version: extended(9),
                ..Default::default()
            },
            ..Default::default()
        };
        let tuning = NV_ENC_TUNING_INFO_NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
        call!(
            self,
            nvEncGetEncodePresetConfigEx,
            codec,
            NV_ENC_PRESET_P1_GUID,
            tuning,
            &raw mut preset
        )?;
        let mut config = preset.presetCfg;
        config.version = extended(9);
        config.gopLength = u32::MAX;
        config.frameIntervalP = 1;
        config.frameFieldMode =
            _NV_ENC_PARAMS_FRAME_FIELD_MODE_NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME;
        let bits = stream.bitrate_kbps.saturating_mul(1000);
        let rate = &mut config.rcParams;
        rate.version = version(1);
        rate.rateControlMode = _NV_ENC_PARAMS_RC_MODE_NV_ENC_PARAMS_RC_CBR;
        rate.averageBitRate = bits;
        rate.maxBitRate = bits;
        rate.set_zeroReorderDelay(1);
        rate.set_enableLookahead(0);
        rate.lookaheadDepth = 0;
        rate.lowDelayKeyFrameScale = 1;
        rate.multiPass = _NV_ENC_MULTI_PASS_NV_ENC_TWO_PASS_QUARTER_RESOLUTION;
        if custom_vbv {
            // One frame's share, so no frame waits behind a large one.
            let share = u64::from(bits) * 1000 / u64::from(stream.fps_millihz().max(1));
            rate.vbvBufferSize = u32::try_from(share).unwrap_or(u32::MAX);
            rate.vbvInitialDelay = rate.vbvBufferSize;
        }
        configure_codec(&mut config, stream, references);

        let mut parameters = NV_ENC_INITIALIZE_PARAMS {
            version: extended(7),
            encodeGUID: codec,
            presetGUID: NV_ENC_PRESET_P1_GUID,
            encodeWidth: stream.width,
            encodeHeight: stream.height,
            maxEncodeWidth: stream.width,
            maxEncodeHeight: stream.height,
            darWidth: stream.width,
            darHeight: stream.height,
            frameRateNum: stream.fps_millihz(),
            frameRateDen: 1000,
            enablePTD: 1,
            tuningInfo: tuning,
            encodeConfig: &raw mut config,
            ..Default::default()
        };
        call!(self, nvEncInitializeEncoder, &raw mut parameters)?;

        let mut output = NV_ENC_CREATE_BITSTREAM_BUFFER {
            version: version(1),
            ..Default::default()
        };
        call!(self, nvEncCreateBitstreamBuffer, &raw mut output)?;
        self.output = output.bitstreamBuffer;
        Ok(())
    }

    fn register(&mut self, surface: &Arc<Surface>) -> Result<()> {
        let pitch = u32::try_from(surface.pitch).context("a surface is too wide")?;
        let mut resource = NV_ENC_REGISTER_RESOURCE {
            version: version(5),
            resourceType: _NV_ENC_INPUT_RESOURCE_TYPE_NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR,
            width: self.width,
            height: self.height,
            pitch,
            resourceToRegister: ptr::with_exposed_provenance_mut(
                usize::try_from(surface.memory).context("a surface has no address")?,
            ),
            bufferFormat: _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ARGB,
            bufferUsage: _NV_ENC_BUFFER_USAGE_NV_ENC_INPUT_IMAGE,
            ..Default::default()
        };
        call!(self, nvEncRegisterResource, &raw mut resource)?;
        self.inputs
            .push((surface.clone(), resource.registeredResource));
        Ok(())
    }

    /// Encodes surface number `input` as frame `number`, the number the client sees.
    pub(crate) fn encode(
        &mut self,
        input: usize,
        number: u32,
        picture: Picture,
    ) -> Result<Encoded> {
        let registered = self.inputs.get(input).context("unknown surface")?.1;
        let cuda = self.cuda.clone();
        let _current = cuda.current()?;
        let mut map = NV_ENC_MAP_INPUT_RESOURCE {
            version: version(4),
            registeredResource: registered,
            ..Default::default()
        };
        call!(self, nvEncMapInputResource, &raw mut map)?;
        let encoded = self.encode_mapped(&map, number, picture);
        call!(self, nvEncUnmapInputResource, map.mappedResource)?;
        encoded
    }

    fn encode_mapped(
        &self,
        map: &NV_ENC_MAP_INPUT_RESOURCE,
        number: u32,
        picture: Picture,
    ) -> Result<Encoded> {
        let flags = match picture {
            Picture::Next => 0,
            Picture::Whole => {
                _NV_ENC_PIC_FLAGS_NV_ENC_PIC_FLAG_FORCEIDR
                    | _NV_ENC_PIC_FLAGS_NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
            }
        };
        let mut parameters = NV_ENC_PIC_PARAMS {
            version: extended(7),
            inputWidth: self.width,
            inputHeight: self.height,
            encodePicFlags: flags,
            frameIdx: number,
            inputTimeStamp: u64::from(number),
            inputBuffer: map.mappedResource,
            outputBitstream: self.output,
            bufferFmt: map.mappedBufferFmt,
            pictureStruct: _NV_ENC_PIC_STRUCT_NV_ENC_PIC_STRUCT_FRAME,
            ..Default::default()
        };
        call!(self, nvEncEncodePicture, &raw mut parameters)?;
        let mut lock = NV_ENC_LOCK_BITSTREAM {
            version: extended(2),
            outputBitstream: self.output,
            ..Default::default()
        };
        // Waits for the GPU to finish the frame.
        call!(self, nvEncLockBitstream, &raw mut lock)?;
        let encoded = Encoded {
            data: if lock.bitstreamBufferPtr.is_null() {
                Vec::new()
            } else {
                // SAFETY: The locked buffer holds this many bytes until it is unlocked below.
                unsafe {
                    std::slice::from_raw_parts(
                        lock.bitstreamBufferPtr.cast::<u8>(),
                        lock.bitstreamSizeInBytes as usize,
                    )
                }
                .to_vec()
            },
            whole: lock.pictureType == _NV_ENC_PIC_TYPE_NV_ENC_PIC_TYPE_IDR,
        };
        call!(self, nvEncUnlockBitstream, self.output)?;
        ensure!(
            !encoded.data.is_empty(),
            "the encoder returned an empty frame"
        );
        Ok(encoded)
    }

    /// Stops using frames `first..=last`, which the client lost, as references. False when some
    /// are no longer kept, so only a whole picture helps.
    pub(crate) fn forget(&mut self, first: u32, last: u32) -> Result<bool> {
        if !self.can_invalidate || last < first || last - first >= REFERENCES - 1 {
            return Ok(false);
        }
        let cuda = self.cuda.clone();
        let _current = cuda.current()?;
        for number in first..=last {
            call!(self, nvEncInvalidateRefFrames, u64::from(number))?;
        }
        Ok(true)
    }
}

fn configure_codec(config: &mut NV_ENC_CONFIG, stream: &Negotiated, references: u32) {
    if stream.codec == 1 {
        config.profileGUID = NV_ENC_HEVC_PROFILE_MAIN_GUID;
        // SAFETY: The preset was queried for HEVC, so this member of the union is the one in use;
        // it holds only integers and raw pointers.
        let codec = unsafe { &mut config.encodeCodecConfig.hevcConfig };
        codec.set_repeatSPSPPS(1);
        codec.idrPeriod = u32::MAX;
        codec.set_chromaFormatIDC(1);
        codec.maxNumRefFramesInDPB = references;
        codec.numRefL0 = 1;
        codec.inputBitDepth = 8;
        codec.outputBitDepth = 8;
        if stream.slices > 1 {
            codec.sliceMode = 3;
            codec.sliceModeData = stream.slices;
        }
        codec.hevcVUIParameters = color_description(stream);
    } else {
        config.profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
        // SAFETY: As above, for H.264.
        let codec = unsafe { &mut config.encodeCodecConfig.h264Config };
        codec.set_repeatSPSPPS(1);
        codec.idrPeriod = u32::MAX;
        codec.chromaFormatIDC = 1;
        codec.entropyCodingMode =
            _NV_ENC_H264_ENTROPY_CODING_MODE_NV_ENC_H264_ENTROPY_CODING_MODE_CABAC;
        codec.maxNumRefFrames = references;
        codec.numRefL0 = 1;
        codec.inputBitDepth = 8;
        codec.outputBitDepth = 8;
        if stream.slices > 1 {
            codec.sliceMode = 3;
            codec.sliceModeData = stream.slices;
        }
        codec.h264VUIParameters = color_description(stream);
    }
}

/// Tells the client's decoder which colors the frames use.
fn color_description(stream: &Negotiated) -> NV_ENC_CONFIG_H264_VUI_PARAMETERS {
    // BT.601, BT.2020 and BT.709, as in the codecs' tables.
    let (primaries, transfer, matrix) = match stream.color_matrix() {
        0 => (6, 6, 6),
        2 => (9, 14, 9),
        _ => (1, 1, 1),
    };
    NV_ENC_CONFIG_H264_VUI_PARAMETERS {
        videoSignalTypePresentFlag: 1,
        videoFormat: 5,
        videoFullRangeFlag: u32::from(stream.full_range()),
        colourDescriptionPresentFlag: 1,
        colourPrimaries: primaries,
        transferCharacteristics: transfer,
        colourMatrix: matrix,
        chromaSampleLocationFlag: 1,
        bitstreamRestrictionFlag: 1,
        ..Default::default()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if self.session.is_null() {
            return;
        }
        let cuda = self.cuda.clone();
        let Ok(_current) = cuda.current() else {
            return;
        };
        // SAFETY: Each handle came from this open session, no frame is being encoded, and the
        // session is closed last.
        unsafe {
            if let Some(unregister) = self.api.nvEncUnregisterResource {
                for (_, registered) in &self.inputs {
                    unregister(self.session, *registered);
                }
            }
            if let (Some(destroy), false) =
                (self.api.nvEncDestroyBitstreamBuffer, self.output.is_null())
            {
                destroy(self.session, self.output);
            }
            if let Some(destroy) = self.api.nvEncDestroyEncoder {
                destroy(self.session);
            }
        }
    }
}
