//! Exercise the real submission, wait, bounds checks, a new bitrate and teardown
//! with a deterministic oneVPL implementation, without opening a graphics driver.

use super::*;
use crate::qsv::runtime::{LEGACY_MEMTYPE_API_MINOR, LEGACY_MIN_API_MINOR};
use crate::qsv::surface::{Shape, SurfaceSlot};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::qsv) enum Mode {
    DelayedWrite,
    PartialOutput,
    Buffering,
    InvalidBounds,
    ChangedBuffer,
    ReducedCapacity,
    UnknownFrameType,
    MissedRecovery,
    ConflictingFlags,
    Software,
    Lost,
    ChangedFormat,
    ChangedReferences,
    ChangedDelay,
    ChangedRateControl,
    ChangedMultiplier,
    /// The device is lost when the encoder closes.
    CloseLost,
    /// Names another rate than it was given once it opens again.
    ReopenChangedRate,
    /// Does not open at 5,000 Kbps.
    RefusesRate,
    RejectCodingOptionBuffers,
    /// A VPL runtime of a GPU without an AV1 encoder, such as Tiger Lake's.
    NoAv1,
    /// It has the encoder, but not for these parameters.
    Av1Refused,
    /// Works as documented.
    Plain,
    /// Pictures on the graphics card are refused at each of these.
    CardAtQuery,
    CardAtInit,
    CardAtPicture,
    /// Init finds too little memory for pictures on the graphics card.
    CardShortOfMemory,
    /// Encodes without ever asking for the texture it was given.
    CardNotRead,
    /// Fails with the third picture on the graphics card.
    CardLater,
    /// Keeps each input until the picture after the next.
    HoldsInput,
    /// Does not open again on the graphics card.
    RateFails,
    /// No picture ever comes out, whichever way.
    Nothing,
    /// Predicts from the picture before whatever it is asked, and keeps its inputs for a while.
    IgnoresReference,
    IgnoresReferenceOnce,
    /// Keeps no picture for later.
    IgnoresMark,
    /// Forgets the kept pictures nobody asked it to forget.
    OtherCommand,
    /// Fails when it is asked for an older reference.
    RepairFails,
    /// Writes every header in a way this host does not read.
    Unreadable,
    UnreadableRepair,
    /// Knows no lists of references.
    NoLists,
    /// Opens with one reference only.
    OneReference,
}

struct Driver {
    mode: Mode,
    params: mfxVideoParam,
    inits: usize,
    stops: usize,
    /// The rate this encoder encodes at, whatever it says: the one it was opened with.
    runs_at: u32,
    /// Init was refused, and Close has not cleared that away: Intel's H.264 encoder refuses Query
    /// until then, as seen on a chip.
    refused: bool,
    submissions: usize,
    syncs: usize,
    force_idr: bool,
    last_mem_type: u16,
    allocator: *mut mfxFrameAllocator,
    device: mfxHDL,
    /// Frames the runtime allocated for itself.
    own: Option<mfxFrameAllocResponse>,
    /// Inputs still locked.
    held: Vec<*mut mfxFrameSurface1>,
    stream: stream::Stream,
    /// What the next picture is, with more than one reference.
    written: Option<Vec<u8>>,
}

unsafe extern "C" fn init(_: mfxInitializationParam, out: *mut mfxSession) -> mfxStatus {
    // SAFETY: the session initializer passes a valid output pointer. Only close
    // releases this allocation. params is a zero-initializable C record.
    unsafe {
        *out = Box::into_raw(Box::new(Driver {
            mode: Mode::DelayedWrite,
            params: zeroed(),
            inits: 0,
            stops: 0,
            runs_at: 0,
            refused: false,
            submissions: 0,
            syncs: 0,
            force_idr: false,
            last_mem_type: u16::MAX,
            allocator: ptr::null_mut(),
            device: ptr::null_mut(),
            own: None,
            held: Vec::new(),
            stream: Default::default(),
            written: None,
        }))
        .cast();
    }
    OK
}

unsafe extern "C" fn close(session: mfxSession) -> mfxStatus {
    // SAFETY: Session calls close exactly once with the allocation returned by init.
    unsafe { drop(Box::from_raw(session.cast::<Driver>())) };
    OK
}

unsafe extern "C" fn query_version(_: mfxSession, out: *mut mfxVersion) -> mfxStatus {
    // SAFETY: create_session supplies a writable version union.
    unsafe { (*out).Version = 2 << 16 };
    OK
}

unsafe extern "C" fn legacy_init(
    implementation: mfxIMPL,
    version: *mut mfxVersion,
    out: *mut mfxSession,
) -> mfxStatus {
    if implementation != (MFX_IMPL_HARDWARE2 | MFX_IMPL_VIA_D3D11) as mfxIMPL
        || version.is_null()
        // SAFETY: the legacy entry point receives a live input/output version.
        || unsafe { (*version).Version } != ((1 << 16) | u32::from(LEGACY_MIN_API_MINOR))
    {
        return mfxStatus_MFX_ERR_UNSUPPORTED;
    }
    // SAFETY: the mock ignores the zero-initialized POD and fills out exactly once.
    unsafe { init(zeroed(), out) }
}

unsafe extern "C" fn legacy_version(_: mfxSession, out: *mut mfxVersion) -> mfxStatus {
    // SAFETY: create_session supplies a writable version union (typical UHD 620 Media SDK 1.28).
    unsafe { (*out).Version = (1 << 16) | 28 };
    OK
}

unsafe extern "C" fn legacy_version_1_13(_: mfxSession, out: *mut mfxVersion) -> mfxStatus {
    // SAFETY: create_session supplies a writable version union.
    unsafe { (*out).Version = (1 << 16) | u32::from(LEGACY_MIN_API_MINOR) };
    OK
}

unsafe extern "C" fn legacy_version_1_19(_: mfxSession, out: *mut mfxVersion) -> mfxStatus {
    // SAFETY: create_session supplies a writable version union.
    unsafe { (*out).Version = (1 << 16) | u32::from(LEGACY_MEMTYPE_API_MINOR) };
    OK
}

unsafe fn has_ext_buffer(param: *const mfxVideoParam, id: impl Into<i64>) -> bool {
    let expected = (id.into() as u32).to_le_bytes();
    // SAFETY: caller ensures `param` and its `ExtParam` slice are live.
    unsafe {
        if param.is_null() || (*param).ExtParam.is_null() {
            return false;
        }
        let ptrs = std::slice::from_raw_parts((*param).ExtParam, usize::from((*param).NumExtParam));
        ptrs.iter()
            .any(|&ptr| !ptr.is_null() && (*ptr).BufferId.to_le_bytes() == expected)
    }
}

unsafe extern "C" fn query(
    session: mfxSession,
    input: *mut mfxVideoParam,
    output: *mut mfxVideoParam,
) -> mfxStatus {
    // SAFETY: Query supplies the mock driver, a live output and a live
    // input except for mode 1 where the input must be null.
    unsafe {
        let driver = &mut *session.cast::<Driver>();
        if matches!(driver.mode, Mode::NoAv1 | Mode::Av1Refused) {
            return if input.is_null() && driver.mode == Mode::Av1Refused {
                OK
            } else {
                mfxStatus_MFX_ERR_UNSUPPORTED
            };
        }
        if input.is_null() && has_ext_buffer(output, MFX_EXTBUFF_AVC_REFLIST_CTRL) {
            return if driver.mode == Mode::NoLists {
                mfxStatus_MFX_ERR_UNSUPPORTED
            } else {
                OK
            };
        }
        if input.is_null() {
            return mfxStatus_MFX_ERR_INVALID_VIDEO_PARAM;
        }
        if driver.refused {
            return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
        }
        if !(*input).ExtParam.is_null() && (*input).ExtParam == (*output).ExtParam {
            return mfxStatus_MFX_ERR_INVALID_VIDEO_PARAM;
        }
        if driver.mode == Mode::RejectCodingOptionBuffers
            && (has_ext_buffer(input, MFX_EXTBUFF_CODING_OPTION2)
                || has_ext_buffer(input, MFX_EXTBUFF_CODING_OPTION))
        {
            return mfxStatus_MFX_ERR_UNSUPPORTED;
        }
        if on_card(&*input) && (driver.allocator.is_null() || driver.mode == Mode::CardAtQuery) {
            return mfxStatus_MFX_ERR_UNSUPPORTED;
        }
        if driver.mode == Mode::OneReference && references(&*input) > 1 {
            return mfxStatus_MFX_ERR_UNSUPPORTED;
        }
        if driver.mode == Mode::ChangedFormat {
            (*output).__bindgen_anon_1.mfx.FrameInfo.Shift = 1;
        }
        raise_to_lowest(&mut *output)
    }
}

/// H.264 has a lowest bitrate, and Query and Init raise a lower one with a warning, as seen on a
/// chip.
fn raise_to_lowest(param: &mut mfxVideoParam) -> mfxStatus {
    // SAFETY: the parameters of an encoder with bitrates.
    unsafe {
        let mfx = &mut param.__bindgen_anon_1.mfx;
        let size = mfx.FrameInfo.__bindgen_anon_1.__bindgen_anon_1;
        let pictures = u64::from(size.Width) * u64::from(size.Height) * 12;
        let second = pictures * u64::from(mfx.FrameInfo.FrameRateExtN)
            / u64::from(mfx.FrameInfo.FrameRateExtD);
        let lowest = (second / 700_000) as u16;
        let encoder = &mut mfx.__bindgen_anon_1.__bindgen_anon_1;
        if mfx.CodecId.to_le_bytes() != MFX_CODEC_AVC.to_le_bytes()
            || mfx.BRCParamMultiplier > 1
            || encoder.__bindgen_anon_2.TargetKbps >= lowest
        {
            return OK;
        }
        encoder.__bindgen_anon_2.TargetKbps = lowest;
        let maximum = encoder.__bindgen_anon_3.MaxKbps;
        encoder.__bindgen_anon_3.MaxKbps = maximum.max(lowest);
    }
    mfxStatus_MFX_WRN_INCOMPATIBLE_VIDEO_PARAM
}

fn asked_rate(param: &mfxVideoParam) -> u32 {
    // SAFETY: the parameters of an encoder with bitrates.
    unsafe {
        let mfx = param.__bindgen_anon_1.mfx;
        let target = mfx.__bindgen_anon_1.__bindgen_anon_1.__bindgen_anon_2;
        u32::from(target.TargetKbps) * u32::from(mfx.BRCParamMultiplier.max(1))
    }
}

unsafe extern "C" fn configure(session: mfxSession, param: *mut mfxVideoParam) -> mfxStatus {
    // SAFETY: the caller keeps the session and its input parameters alive.
    let driver = unsafe { &mut *session.cast::<Driver>() };
    if driver.inits != driver.stops {
        return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
    }
    driver.inits += 1;
    driver.stream.begin();
    // SAFETY: params is a C value. Never retain references to the caller's extensions.
    driver.params = unsafe { *param };
    driver.params.ExtParam = ptr::null_mut();
    driver.params.NumExtParam = 0;
    let rate = asked_rate(&driver.params);
    if driver.mode == Mode::RefusesRate && rate == 5_000
        || driver.mode == Mode::RateFails && driver.inits > 1 && on_card(&driver.params)
    {
        driver.refused = true;
        return mfxStatus_MFX_ERR_DEVICE_FAILED;
    }
    if on_card(&driver.params) {
        if driver.mode == Mode::CardAtInit {
            driver.refused = true;
            return mfxStatus_MFX_ERR_INVALID_VIDEO_PARAM;
        }
        if driver.mode == Mode::CardShortOfMemory {
            driver.refused = true;
            return mfxStatus_MFX_ERR_MEMORY_ALLOC;
        }
        // SAFETY: the allocator lives as long as the session; checked at Query.
        let status = unsafe { card::allocate_own(driver) };
        if status != OK {
            return status;
        }
    }
    let status = raise_to_lowest(&mut driver.params);
    driver.runs_at = asked_rate(&driver.params);
    if driver.mode == Mode::Software {
        WRN_PARTIAL_ACCELERATION
    } else {
        status
    }
}

unsafe extern "C" fn applied(session: mfxSession, param: *mut mfxVideoParam) -> mfxStatus {
    // SAFETY: get_video_param supplies a live output for the stored C value.
    unsafe {
        let driver = &*session.cast::<Driver>();
        *param = driver.params;
        let mfx = &mut (*param).__bindgen_anon_1.mfx;
        let enc = &mut mfx.__bindgen_anon_1.__bindgen_anon_1;
        match driver.mode {
            Mode::ChangedReferences => enc.NumRefFrame = 2,
            Mode::ChangedDelay => enc.GopRefDist = 3,
            Mode::ChangedRateControl => enc.RateControlMethod = MFX_RATECONTROL_VBR as u16,
            Mode::ChangedMultiplier => mfx.BRCParamMultiplier = 2,
            Mode::ReopenChangedRate if driver.inits > 1 => enc.__bindgen_anon_2.TargetKbps = 1,
            _ => {}
        }
    }
    OK
}

unsafe extern "C" fn encode(
    session: mfxSession,
    ctrl: *mut mfxEncodeCtrl,
    surface: *mut mfxFrameSurface1,
    output: *mut mfxBitstream,
    sync: *mut mfxSyncPoint,
) -> mfxStatus {
    // SAFETY: submit passes the mock driver handle, a live input surface, and any
    // non-null control pointer refers to a live submission descriptor.
    let driver = unsafe { &mut *session.cast::<Driver>() };
    driver.submissions += 1;
    if !surface.is_null() {
        // SAFETY: `surface` is the live mfxFrameSurface1 submitted by Session::submit.
        driver.last_mem_type = unsafe { (*surface).Data.MemType };
        // SAFETY: the same surface, whose picture is complete by now.
        let status = unsafe { card::read(driver, surface) };
        if status != OK {
            return status;
        }
    }
    if matches!(driver.mode, Mode::Buffering | Mode::Nothing) {
        return ERR_MORE_DATA;
    }
    if driver.mode == Mode::DelayedWrite {
        match driver.submissions {
            1 => return WRN_DEVICE_BUSY,
            2 => return ERR_NOT_ENOUGH_BUFFER,
            _ => {}
        }
    }
    // SAFETY: the caller provides a sync point out parameter. The output
    // descriptor is retained by the session until sync completes.
    unsafe {
        driver.force_idr = !ctrl.is_null() && (*ctrl).FrameType & MFX_FRAMETYPE_IDR as u16 != 0;
        *sync = output.cast();
        if references(&driver.params) > 1 {
            let list = (!ctrl.is_null() && (*ctrl).NumExtParam == 1)
                .then(|| &*(*(*ctrl).ExtParam).cast::<mfxExtAVCRefListCtrl>());
            let written = driver.stream.picture(
                driver.mode,
                &driver.params,
                driver.force_idr,
                list,
                (*surface).Data.FrameOrder,
            );
            match written {
                Ok(written) => driver.written = Some(written),
                Err(status) => return status,
            }
        } else if !ctrl.is_null() && (*ctrl).NumExtParam != 0 {
            return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
        } else {
            driver
                .stream
                .plain(driver.force_idr, references(&driver.params));
        }
    }
    OK
}

unsafe extern "C" fn sync(session: mfxSession, point: mfxSyncPoint, _: u32) -> mfxStatus {
    // SAFETY: encode returned the live output descriptor as its sync point.
    let (driver, output) = unsafe {
        (
            &mut *session.cast::<Driver>(),
            &mut *point.cast::<mfxBitstream>(),
        )
    };
    driver.syncs += 1;
    match driver.mode {
        Mode::PartialOutput => return mfxStatus_MFX_ERR_NONE_PARTIAL_OUTPUT,
        Mode::Lost => return ERR_DEVICE_LOST,
        Mode::DelayedWrite if driver.syncs == 1 => return WRN_IN_EXECUTION,
        _ => {}
    }
    if driver.mode == Mode::InvalidBounds {
        output.DataOffset = output.MaxLength;
        output.DataLength = 1;
        return OK;
    }
    if output.MaxLength < 4 || output.Data.is_null() {
        return ERR_NOT_ENOUGH_BUFFER;
    }
    // SAFETY: the session supplies a live output buffer of at least four bytes.
    unsafe { output.Data.add(3).write(42) };
    output.DataOffset = 3;
    output.DataLength = 1;
    if let Some(written) = driver.written.take() {
        assert!(written.len() + 3 <= output.MaxLength as usize);
        // SAFETY: the live output buffer has room for it.
        unsafe { ptr::copy_nonoverlapping(written.as_ptr(), output.Data.add(3), written.len()) };
        output.DataLength = written.len() as u32;
    }
    if driver.mode == Mode::ChangedBuffer {
        output.Data = ptr::null_mut();
    } else if driver.mode == Mode::ReducedCapacity {
        output.MaxLength = 3;
    }
    output.FrameType = match driver.mode {
        Mode::UnknownFrameType => 0,
        Mode::ConflictingFlags => (MFX_FRAMETYPE_IDR | MFX_FRAMETYPE_P) as u16,
        Mode::MissedRecovery if driver.syncs > 1 => MFX_FRAMETYPE_P as u16,
        _ if driver.force_idr => MFX_FRAMETYPE_IDR as u16,
        _ => MFX_FRAMETYPE_P as u16,
    };
    OK
}

unsafe extern "C" fn no_impl(_: mfxSession, _: *mut mfxIMPL) -> mfxStatus {
    mfxStatus_MFX_ERR_UNSUPPORTED
}
unsafe extern "C" fn set_handle(
    session: mfxSession,
    _: mfxHandleType,
    device: mfxHDL,
) -> mfxStatus {
    // SAFETY: the session is a live Driver.
    unsafe { (*session.cast::<Driver>()).device = device };
    OK
}
unsafe extern "C" fn set_allocator(
    session: mfxSession,
    allocator: *mut mfxFrameAllocator,
) -> mfxStatus {
    // SAFETY: the session is a live Driver.
    let driver = unsafe { &mut *session.cast::<Driver>() };
    if !driver.allocator.is_null() || driver.inits != 0 {
        return mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR;
    }
    driver.allocator = allocator;
    OK
}
fn references(param: &mfxVideoParam) -> u16 {
    // SAFETY: the parameters of an encoder.
    unsafe {
        let mfx = param.__bindgen_anon_1.mfx;
        mfx.__bindgen_anon_1.__bindgen_anon_1.NumRefFrame
    }
}
fn on_card(param: &mfxVideoParam) -> bool {
    param.IOPattern == MFX_IOPATTERN_IN_VIDEO_MEMORY as u16
}
unsafe extern "C" fn query_io(
    _: mfxSession,
    _: *mut mfxVideoParam,
    _: *mut mfxFrameAllocRequest,
) -> mfxStatus {
    OK
}
unsafe extern "C" fn stop(session: mfxSession) -> mfxStatus {
    // SAFETY: the driver is live until MFXClose, and so are its allocator and held inputs.
    unsafe {
        let driver = &mut *session.cast::<Driver>();
        if driver.inits == driver.stops {
            return mfxStatus_MFX_ERR_NOT_INITIALIZED;
        }
        if driver.mode == Mode::CloseLost {
            return ERR_DEVICE_LOST;
        }
        driver.stops += 1;
        driver.refused = false;
        for surface in driver.held.drain(..) {
            (*surface).Data.Locked = 0;
        }
        card::free_own(driver);
    }
    OK
}

fn runtime() -> Result<Runtime> {
    Ok(Runtime {
        _library: libloading::os::windows::Library::this()?.into(),
        initialize: Some(init),
        init_legacy: None,
        close,
        query_version,
        query_impl: no_impl,
        set_handle,
        set_allocator: Some(set_allocator),
        sync,
        encode_query: query,
        query_io,
        encode_init: configure,
        encode_close: stop,
        encode_frame: encode,
        get_video_param: applied,
    })
}

fn start(mode: Mode) -> Result<(SurfaceSlot, Session)> {
    let coded = Negotiated {
        width: 320,
        height: 192,
        fps: 60,
        codec: 0,
        references: 1,
        ..Default::default()
    };
    let mut session = Session::start(runtime()?, Path::new("mock"), 0, &coded)?;
    // SAFETY: init constructed this session from a live Driver.
    unsafe { (*session.raw.cast::<Driver>()).mode = mode };
    session.configure(&coded, 10_000)?;
    let slot = SurfaceSlot::new(
        session.frame_info(),
        Shape::new(&coded)?,
        session.uses_vpl(),
        session.supports_mem_type(),
    )?;
    Ok((slot, session))
}

/// The stand-in for a runtime that reads its pictures from D3D11 textures as Intel documents it.
pub(in crate::qsv) mod card;
pub(in crate::qsv) mod stream;

fn driver(session: &Session) -> &Driver {
    // SAFETY: the mock is synchronous and the borrow ends before another
    // driver call or destruction of the session.
    unsafe { &*session.raw.cast::<Driver>() }
}

#[test]
fn legacy_runtime_uses_selected_adapter_and_declines_av1() -> Result<()> {
    let coded = Negotiated {
        width: 320,
        height: 192,
        fps: 60,
        codec: 1,
        ..Default::default()
    };
    let legacy = Runtime {
        initialize: None,
        init_legacy: Some(legacy_init),
        query_version: legacy_version,
        ..runtime()?
    };
    let mut session = Session::start(legacy, Path::new("mock"), 1, &coded)?;
    assert!(!session.uses_vpl());
    let mut av1 = coded.clone();
    av1.codec = 2;
    let error = session.configure(&av1, 10_000).unwrap_err();
    assert!(error.is::<NotOnThisGpu>(), "{error:#}");
    session.configure(&coded, 10_000)?;
    let mut slot = SurfaceSlot::new(
        session.frame_info(),
        Shape::new(&coded)?,
        session.uses_vpl(),
        session.supports_mem_type(),
    )?;
    let now = Instant::now();
    assert!(session.submit(&mut slot, true, now, now, 0)?.idr);
    assert_eq!(
        driver(&session).last_mem_type,
        MFX_MEMTYPE_SYSTEM_MEMORY as u16
    );
    Ok(())
}

#[test]
fn a_gpu_without_av1_is_told_from_a_driver_that_refuses_it() -> Result<()> {
    let av1 = Negotiated {
        width: 320,
        height: 192,
        fps: 60,
        codec: 2,
        ..Default::default()
    };
    for (mode, lacking) in [(Mode::NoAv1, true), (Mode::Av1Refused, false)] {
        let mut session = Session::start(runtime()?, Path::new("mock"), 0, &av1)?;
        // SAFETY: init constructed this session from a live Driver.
        unsafe { (*session.raw.cast::<Driver>()).mode = mode };
        let error = session.configure(&av1, 10_000).unwrap_err();
        assert_eq!(error.is::<NotOnThisGpu>(), lacking, "{error:#}");
    }
    Ok(())
}

#[test]
fn legacy_media_sdk_gates_p010_and_retries_without_unsupported_coding_buffers() -> Result<()> {
    let sdr = Negotiated {
        width: 320,
        height: 192,
        fps: 60,
        codec: 0,
        ..Default::default()
    };
    let hdr = Negotiated {
        codec: 1,
        hdr: true,
        ..sdr.clone()
    };

    // Media SDK 1.13 supports 8-bit encoding, leaves reserved `mfxFrameData::MemType` zero,
    // and retries when older drivers refuse mfxExtCodingOption2 / mfxExtCodingOption, while
    // declining 10-bit P010.
    let legacy_13 = Runtime {
        initialize: None,
        init_legacy: Some(legacy_init),
        query_version: legacy_version_1_13,
        ..runtime()?
    };
    let mut session = Session::start(legacy_13, Path::new("mock"), 1, &sdr)?;
    assert!(!session.supports_mem_type());
    assert!(!session.supports_p010());
    assert!(session.configure(&hdr, 10_000).is_err());
    // SAFETY: init constructed this session from a live Driver.
    unsafe { (*session.raw.cast::<Driver>()).mode = Mode::RejectCodingOptionBuffers };
    session.configure(&sdr, 10_000)?;
    assert!(!session.coding2_enabled && !session.coding1_enabled);
    let mut slot = SurfaceSlot::new(
        session.frame_info(),
        Shape::new(&sdr)?,
        session.uses_vpl(),
        session.supports_mem_type(),
    )?;
    let now = Instant::now();
    assert!(session.submit(&mut slot, true, now, now, 0)?.idr);
    assert_eq!(driver(&session).last_mem_type, 0);
    // A new bitrate must keep the narrowed extension list rather than reattaching rejected buffers.
    session.change_bitrate(15_000)?;
    assert_eq!(session.applied_bitrate(), 15_000);
    assert_eq!(driver(&session).inits, 2);
    assert!(!session.coding2_enabled && !session.coding1_enabled);

    // Media SDK 1.19+ sets `MemType` and accepts 10-bit P010 HEVC.
    let legacy_19 = Runtime {
        initialize: None,
        init_legacy: Some(legacy_init),
        query_version: legacy_version_1_19,
        ..runtime()?
    };
    let mut hdr_session = Session::start(legacy_19, Path::new("mock"), 1, &hdr)?;
    assert!(hdr_session.supports_mem_type());
    assert!(hdr_session.supports_p010());
    hdr_session.configure(&hdr, 10_000)?;
    let mut hdr_slot = SurfaceSlot::new(
        hdr_session.frame_info(),
        Shape::new(&hdr)?,
        hdr_session.uses_vpl(),
        hdr_session.supports_mem_type(),
    )?;
    assert!(hdr_session.submit(&mut hdr_slot, true, now, now, 0)?.idr);
    assert_eq!(
        driver(&hdr_session).last_mem_type,
        MFX_MEMTYPE_SYSTEM_MEMORY as u16
    );
    Ok(())
}

#[test]
fn submission_retries_busy_grows_waits_and_takes_a_new_rate() -> Result<()> {
    let (mut slot, mut session) = start(Mode::DelayedWrite)?;
    let now = Instant::now();
    for (index, keyframe) in [true, false, true].into_iter().enumerate() {
        if index == 2 {
            session.change_bitrate(18_000)?;
        }
        let output = session.submit(&mut slot, false, now, now, 64)?;
        assert_eq!(output.bytes, [42]);
        assert_eq!(output.idr, keyframe);
    }
    assert_eq!(session.frame_index(), 3);
    assert_eq!(session.applied_bitrate(), 18_000);
    assert!(session.bitstream.len() > MIN_BITSTREAM_BYTES);
    Ok(())
}

#[test]
fn rejects_partial_acceleration_or_driver_format_substitution() {
    assert!(start(Mode::Software).is_err());
    assert!(start(Mode::ChangedFormat).is_err());
    assert!(start(Mode::ChangedReferences).is_err());
    assert!(start(Mode::ChangedDelay).is_err());
    assert!(start(Mode::ChangedRateControl).is_err());
    assert!(start(Mode::ChangedMultiplier).is_err());
}

/// Intel's driver for the UHD 620 took a Reset, named the new rate from then on, and encoded at the
/// old one. So what counts is the rate an encoder was opened with, not what it says.
#[test]
fn a_new_rate_opens_the_encoder_again_because_only_that_changes_it() -> Result<()> {
    let (mut slot, mut session) = start(Mode::Plain)?;
    let now = Instant::now();
    session.submit(&mut slot, true, now, now, 0)?;
    for (times, rate) in [(1, 7_500), (2, 18_000), (3, 2_000)] {
        session.change_bitrate(rate)?;
        assert_eq!(session.applied_bitrate(), rate);
        assert_eq!(driver(&session).runs_at, rate);
        assert!(session.submit(&mut slot, false, now, now, 0)?.idr);
        assert!(!session.submit(&mut slot, false, now, now, 0)?.idr);
        session.change_bitrate(rate)?;
        let d = driver(&session);
        assert_eq!((d.inits, d.stops), (times + 1, times), "one at a time");
    }
    Ok(())
}

#[test]
fn a_rate_the_driver_does_not_open_at_leaves_the_stream_at_the_one_before() -> Result<()> {
    let (mut slot, mut session) = start(Mode::RefusesRate)?;
    let now = Instant::now();
    session.submit(&mut slot, true, now, now, 0)?;
    // Every picture asks for it again. It is tried once.
    for _ in 0..3 {
        session.change_bitrate(5_000)?;
        assert_eq!(session.applied_bitrate(), 10_000);
        assert_eq!(
            (driver(&session).inits, driver(&session).runs_at),
            (3, 10_000)
        );
        assert_eq!(session.settled(5_000), Some(Settled::Refused(10_000)));
    }
    assert!(session.submit(&mut slot, false, now, now, 0)?.idr);
    assert_eq!(session.settled(6_000), None);
    session.change_bitrate(6_000)?;
    assert_eq!(driver(&session).runs_at, 6_000);
    assert_eq!(session.settled(6_000), Some(Settled::AsAsked));
    // Another try after a rate that worked.
    session.change_bitrate(5_000)?;
    assert_eq!(
        (driver(&session).inits, driver(&session).runs_at),
        (6, 6_000)
    );
    Ok(())
}

#[test]
fn a_rate_below_the_lowest_one_of_h264_keeps_the_stream_going() -> Result<()> {
    // 320x192 at 60 fps has no H.264 below 63 Kbps.
    let (mut slot, mut session) = start(Mode::Plain)?;
    let now = Instant::now();
    session.submit(&mut slot, true, now, now, 0)?;
    // The second and third end where the first did, and open nothing.
    for (asked, applied, inits) in [
        (50, 63, 2),
        (40, 63, 2),
        (62, 63, 2),
        (63, 63, 2),
        (5_000, 5_000, 3),
        (40, 63, 4),
        (64, 64, 5),
    ] {
        session.change_bitrate(asked)?;
        assert_eq!(session.applied_bitrate(), applied, "{asked}");
        let settled = if asked < applied {
            Settled::Raised(applied)
        } else {
            Settled::AsAsked
        };
        assert_eq!(session.settled(asked), Some(settled), "{asked}");
        assert_eq!(driver(&session).inits, inits, "{asked}");
        assert_eq!(driver(&session).runs_at, applied, "{asked}");
        session.submit(&mut slot, false, now, now, 0)?;
    }

    // A stream that starts there.
    let coded = session.coded.clone();
    let mut session = Session::start(runtime()?, Path::new("mock"), 0, &coded)?;
    session.configure(&coded, 40)?;
    assert_eq!(session.applied_bitrate(), 63);
    Ok(())
}

#[test]
fn a_rate_above_what_h264_pictures_hold_is_lowered_and_named() -> Result<()> {
    // 320x192 at 60 fps: 22,118 Kbps, less a tenth.
    let (mut slot, mut session) = start(Mode::Plain)?;
    let now = Instant::now();
    session.submit(&mut slot, true, now, now, 0)?;
    for (asked, applied, inits) in [
        (50_000, 19_906, 2),
        (90_000, 19_906, 2),
        (19_000, 19_000, 3),
    ] {
        session.change_bitrate(asked)?;
        assert_eq!(driver(&session).runs_at, applied, "{asked}");
        assert_eq!(driver(&session).inits, inits, "{asked}");
        let settled = if asked > applied {
            Settled::Lowered(applied)
        } else {
            Settled::AsAsked
        };
        assert_eq!(session.settled(asked), Some(settled), "{asked}");
    }
    Ok(())
}

#[test]
fn a_failed_reopen_or_lost_device_blocks_submission_without_retrying() -> Result<()> {
    for mode in [Mode::CloseLost, Mode::ReopenChangedRate] {
        let (mut slot, mut session) = start(mode)?;
        assert!(session.change_bitrate(7_500).is_err());
        assert_eq!(session.lost().is_some(), mode == Mode::CloseLost);
        assert!(session.change_bitrate(7_500).is_err());
        let now = Instant::now();
        assert!(session.submit(&mut slot, false, now, now, 0).is_err());
        let d = driver(&session);
        // The new rate, and then the one before.
        assert_eq!(d.inits, if mode == Mode::CloseLost { 1 } else { 3 });
        assert_eq!(d.submissions, 0);
    }
    Ok(())
}

#[test]
fn high_rates_are_scaled_once() -> Result<()> {
    let (_slot, mut session) = start(Mode::DelayedWrite)?;
    // H.264 has a limit far below for this size.
    session.coded.codec = 1;
    session.change_bitrate(120_001)?;
    assert_eq!(session.applied_bitrate(), 120_000);
    assert_eq!(session.settled(120_001), Some(Settled::AsAsked));
    session.change_bitrate(120_001)?;
    session.change_bitrate(10_000)?;
    let d = driver(&session);
    assert_eq!((d.inits, d.runs_at), (3, 10_000));
    Ok(())
}

#[test]
fn never_delivers_incomplete_or_invalid_output() -> Result<()> {
    for mode in [
        Mode::PartialOutput,
        Mode::Buffering,
        Mode::Lost,
        Mode::InvalidBounds,
        Mode::ReducedCapacity,
        Mode::ChangedBuffer,
        Mode::UnknownFrameType,
        Mode::ConflictingFlags,
    ] {
        let (mut slot, mut session) = start(mode)?;
        let now = Instant::now();
        assert!(session.submit(&mut slot, false, now, now, 0).is_err());
        assert_eq!(session.lost().is_some(), mode == Mode::Lost);
        assert!(session.ready().is_err());
        assert!(session.change_bitrate(20_000).is_err());
    }
    Ok(())
}

#[test]
fn ignored_recovery_request_cannot_publish_a_delta_as_a_join_picture() -> Result<()> {
    let (mut slot, mut session) = start(Mode::MissedRecovery)?;
    let now = Instant::now();
    assert!(session.submit(&mut slot, false, now, now, 0)?.idr);
    assert!(!session.submit(&mut slot, false, now, now, 0)?.idr);
    assert!(session.submit(&mut slot, true, now, now, 0).is_err());
    assert!(driver(&session).force_idr);
    assert!(session.ready().is_err());
    assert_eq!(session.frame_index(), 2);
    Ok(())
}

#[test]
fn hevc_gets_a_keyframe_before_its_picture_order_count_reaches_16_bits() -> Result<()> {
    // Rubylight #213, as on AMD and NVIDIA. Only HEVC forces it.
    let rollover = butterpollo_media_policy::ltr::HEVC_POC_ROLLOVER_FRAMES;
    for (codec, keyframe) in [(0, false), (1, true)] {
        let (mut slot, mut session) = start(Mode::DelayedWrite)?;
        session.coded.codec = codec;
        let now = Instant::now();
        assert!(session.submit(&mut slot, false, now, now, 0)?.idr);
        session.frame_index = rollover - 1;
        for expected in [false, keyframe, false] {
            assert_eq!(
                session.submit(&mut slot, false, now, now, 0)?.idr,
                expected,
                "codec {codec}"
            );
        }
    }
    Ok(())
}
