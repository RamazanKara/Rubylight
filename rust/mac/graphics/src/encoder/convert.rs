//! Captured pictures as the encoder's own input: scaled, in the stream's matrix and range.

mod chroma;

use super::{
    NotOnThisGpu,
    failure::check,
    panel,
    plan::{Matrix, Plan},
};
use crate::{
    capture::{GpuImage, Pixel},
    overlay::Overlay,
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::display_policy;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_video::{
    CVAttachmentMode, CVPixelBuffer, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferColorPrimaries_ITU_R_2020, kCVImageBufferColorPrimaries_SMPTE_C,
    kCVImageBufferColorPrimariesKey, kCVImageBufferTransferFunction_ITU_R_709_2,
    kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ, kCVImageBufferTransferFunctionKey,
    kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVImageBufferYCbCrMatrix_ITU_R_2020, kCVImageBufferYCbCrMatrixKey, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    kCVPixelFormatType_420YpCbCr10BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
    kCVPixelFormatType_444YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange,
    kCVPixelFormatType_444YpCbCr10BiPlanarFullRange,
    kCVPixelFormatType_444YpCbCr10BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTPixelTransferSession, VTSessionSetProperty, kVTDownsamplingMode_Average,
    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
    kVTPixelTransferPropertyKey_DownsamplingMode, kVTPixelTransferPropertyKey_RealTime,
    kVTPixelTransferPropertyKey_ScalingMode, kVTScalingMode_Letterbox, kVTScalingMode_Normal,
};
use std::ptr::{NonNull, null_mut};

/// Whether a stream in `matrix` can take the colours of this picture. HDR pictures exist only as
/// captured surfaces.
pub(super) fn takes(matrix: Matrix, image: &GpuImage) -> bool {
    match image.pixel {
        Pixel::Bgra8 => true,
        Pixel::Rgba10Pq => matrix == Matrix::Pq && image.pixel_buffer().is_some(),
        _ => false,
    }
}

/// How a stream's colours are signalled.
pub(super) struct Signal {
    pub primaries: &'static CFString,
    pub transfer: &'static CFString,
    pub matrix: &'static CFString,
}

pub(super) fn signal(matrix: Matrix) -> Signal {
    // SAFETY: These are constant strings of CoreVideo. The two transfer functions of the
    // standards are the same curve, and CoreVideo has a name only for BT.709's.
    unsafe {
        match matrix {
            Matrix::Bt601 => Signal {
                primaries: kCVImageBufferColorPrimaries_SMPTE_C,
                transfer: kCVImageBufferTransferFunction_ITU_R_709_2,
                matrix: kCVImageBufferYCbCrMatrix_ITU_R_601_4,
            },
            Matrix::Pq => Signal {
                primaries: kCVImageBufferColorPrimaries_ITU_R_2020,
                transfer: kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ,
                matrix: kCVImageBufferYCbCrMatrix_ITU_R_2020,
            },
            Matrix::Bt709 => Signal {
                primaries: kCVImageBufferColorPrimaries_ITU_R_709_2,
                transfer: kCVImageBufferTransferFunction_ITU_R_709_2,
                matrix: kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            },
        }
    }
}

/// Recycled picture memory that the GPU and the encoder read without a copy.
struct Pool(CFRetained<CVPixelBufferPool>);

impl Pool {
    fn new(width: u32, height: u32, format: u32) -> Result<Self> {
        let number = |value: u32| CFNumber::new_i64(value.into());
        let (width, height, format) = (number(width), number(height), number(format));
        let surface = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: These are constant strings of CoreVideo.
        let keys = unsafe {
            [
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                objc2_core_video::kCVPixelBufferMetalCompatibilityKey,
            ]
        };
        let values: [&CFType; 5] = [&width, &height, &format, &surface, CFBoolean::new(true)];
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let mut pool = null_mut();
        // SAFETY: The attributes have the documented types, and `pool` receives a +1 reference.
        let pool = unsafe {
            let status = CVPixelBufferPool::create(
                None,
                None,
                Some(attributes.as_opaque()),
                NonNull::from(&mut pool),
            );
            check(status, "no memory for the encoder's pictures")?;
            CFRetained::from_raw(NonNull::new(pool).context("CoreVideo gave no picture pool")?)
        };
        Ok(Self(pool))
    }

    fn take(&self) -> Result<CFRetained<CVPixelBuffer>> {
        let mut buffer = null_mut();
        // SAFETY: `buffer` receives a +1 reference.
        unsafe {
            let status =
                CVPixelBufferPool::create_pixel_buffer(None, &self.0, NonNull::from(&mut buffer));
            check(status, "no memory for a picture")?;
            Ok(CFRetained::from_raw(
                NonNull::new(buffer).context("CoreVideo gave no picture")?,
            ))
        }
    }
}

/// CPU access to a buffer that nothing else uses.
struct Locked<'a>(&'a CVPixelBuffer);

impl<'a> Locked<'a> {
    fn new(buffer: &'a CVPixelBuffer) -> Result<Self> {
        // SAFETY: The matching unlock is in `drop`.
        let status = unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags(0)) };
        check(status, "a picture's memory could not be reached")?;
        Ok(Self(buffer))
    }
    /// `plane` 0 or 1 of a two-plane picture.
    fn plane(&mut self, plane: usize) -> Result<(NonNull<u8>, usize, usize)> {
        let base = CVPixelBufferGetBaseAddressOfPlane(self.0, plane);
        let stride = CVPixelBufferGetBytesPerRowOfPlane(self.0, plane);
        let rows = CVPixelBufferGetHeightOfPlane(self.0, plane);
        Ok((
            NonNull::new(base.cast()).context("a picture without memory")?,
            stride,
            rows,
        ))
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: Balances the lock taken in `new`, with the same flags.
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags(0)) };
    }
}

pub(super) struct Converter {
    filter_hdr: bool,
    chroma: Option<chroma::Filter>,
    plan: Plan,
    transfer: CFRetained<VTPixelTransferSession>,
    pool: Pool,
    /// For pictures in host memory, of this size.
    upload: Option<((u32, u32), Pool)>,
    letterboxed: bool,
    panel: panel::Panel,
}

fn new_transfer() -> Result<CFRetained<VTPixelTransferSession>> {
    let mut transfer = null_mut();
    // SAFETY: `transfer` receives a +1 reference.
    Ok(unsafe {
        let status = VTPixelTransferSession::create(None, NonNull::from(&mut transfer));
        check(status, "the colour conversion could not start")?;
        CFRetained::from_raw(
            NonNull::new(transfer).context("VideoToolbox gave no colour conversion")?,
        )
    })
}

/// CPU readers need packed BGRA, independent of the capture's native layout.
pub(crate) fn readable_bgra(
    source: &CVPixelBuffer,
    width: u32,
    height: u32,
) -> Result<CFRetained<CVPixelBuffer>> {
    let picture = Pool::new(width, height, kCVPixelFormatType_32BGRA)?.take()?;
    let transfer = new_transfer()?;
    // SAFETY: The captured source is immutable and the destination private.
    let status = unsafe { transfer.transfer_image(source, &picture) };
    check(status, "could not read back a video-range picture")?;
    Ok(picture)
}

pub(super) struct Input {
    pub picture: CFRetained<CVPixelBuffer>,
    pub loan: Option<std::sync::Arc<crate::capture::Loan>>,
}

impl Converter {
    pub fn new(plan: Plan) -> Result<Self> {
        let transfer = new_transfer()?;
        let filter_hdr = plan.matrix == Matrix::Pq
            && !plan.yuv444
            && plan.width.is_multiple_of(2)
            && plan.height.is_multiple_of(2);
        if filter_hdr {
            chroma::prepare();
        }
        let mut this = Self {
            filter_hdr,
            chroma: None,
            pool: Pool::new(
                plan.width,
                plan.height,
                match (plan.yuv444, plan.ten_bit, plan.full_range) {
                    (false, false, false) => kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                    (false, false, true) => kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                    (false, true, false) => kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
                    (false, true, true) => kCVPixelFormatType_420YpCbCr10BiPlanarFullRange,
                    (true, false, false) => kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange,
                    (true, false, true) => kCVPixelFormatType_444YpCbCr8BiPlanarFullRange,
                    (true, true, false) => kCVPixelFormatType_444YpCbCr10BiPlanarVideoRange,
                    (true, true, true) => kCVPixelFormatType_444YpCbCr10BiPlanarFullRange,
                },
            )?,
            plan,
            transfer,
            upload: None,
            letterboxed: false,
            panel: panel::Panel::default(),
        };
        // SAFETY: These are constant strings of VideoToolbox.
        unsafe {
            this.set(kVTPixelTransferPropertyKey_RealTime, CFBoolean::new(true))?;
            this.set(
                kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                signal(plan.matrix).matrix,
            )?;
            // Ask for averaged chroma when supported. On M5 the transfer
            // can still select the top-left sample of each 2x2 block.
            this.set(
                kVTPixelTransferPropertyKey_DownsamplingMode,
                kVTDownsamplingMode_Average,
            )?;
        }
        this.letterbox(false)?;
        Ok(this)
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<()> {
        // SAFETY: Callers pair each key with a value of its documented type.
        let status = unsafe { VTSessionSetProperty(&self.transfer, key, Some(value)) };
        check(status, "the colour conversion refused a setting")
    }

    fn letterbox(&mut self, letterboxed: bool) -> Result<()> {
        // SAFETY: These are constant strings of VideoToolbox.
        unsafe {
            self.set(
                kVTPixelTransferPropertyKey_ScalingMode,
                if letterboxed {
                    kVTScalingMode_Letterbox
                } else {
                    kVTScalingMode_Normal
                },
            )?;
        }
        self.letterboxed = letterboxed;
        Ok(())
    }

    /// The encoder input owns either a private copy or a retained native surface.
    pub fn convert(&mut self, image: &GpuImage, overlay: Option<&Overlay>) -> Result<Input> {
        let target = (self.plan.width, self.plan.height);
        if let Some(overlay) = overlay {
            overlay.validate([target.0, target.1])?;
        }
        if !takes(self.plan.matrix, image) {
            return Err(
                NotOnThisGpu("The captured colours do not match the video format.".into()).into(),
            );
        }
        // Never label or draw into a ScreenCaptureKit buffer. A menu always
        // uses a private output, even when no colour conversion is needed.
        if overlay.is_none()
            && let Some(wanted) = self.plan.native_capture()
            && let Some((picture, loan)) = image.native_surface(wanted)
        {
            return Ok(Input {
                picture,
                loan: Some(loan),
            });
        }
        let (_, _, width, height) = display_policy::letterbox((image.width, image.height), target);
        let letterboxed = (width, height) != target;
        if letterboxed != self.letterboxed {
            self.letterbox(letterboxed)?;
        }
        let uploaded;
        let source = match image.pixel_buffer() {
            Some(buffer) => buffer,
            None => {
                uploaded = self.upload(image)?;
                &*uploaded
            }
        };
        let picture = self.pool.take()?;
        self.transfer_picture(source, &picture)?;
        self.label(&picture);
        if let Some(overlay) = overlay {
            self.menu(overlay, &picture)?;
        }
        Ok(Input {
            picture,
            loan: None,
        })
    }

    fn transfer_picture(&mut self, source: &CVPixelBuffer, picture: &CVPixelBuffer) -> Result<()> {
        use objc2_core_video::{
            CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
        };
        if self.filter_hdr
            && CVPixelBufferGetPixelFormatType(source)
                == kCVPixelFormatType_444YpCbCr10BiPlanarFullRange
            && CVPixelBufferGetWidth(source) == self.plan.width as usize
            && CVPixelBufferGetHeight(source) == self.plan.height as usize
        {
            match self.filter_picture(source, picture) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => {
                    tracing::info!(%error, "using VideoToolbox for HDR colour conversion");
                    self.filter_hdr = false;
                    self.chroma = None;
                }
            }
        }
        // SAFETY: Both buffers are live, and no one else uses the new one yet.
        let status = unsafe { self.transfer.transfer_image(source, picture) };
        check(status, "a picture could not be converted")
    }

    fn filter_picture(&mut self, source: &CVPixelBuffer, picture: &CVPixelBuffer) -> Result<bool> {
        if self.chroma.is_none() {
            self.chroma = chroma::Filter::ready()?;
        }
        let Some(filter) = &self.chroma else {
            return Ok(false);
        };
        filter.run(source, picture, self.plan.full_range)?;
        Ok(true)
    }

    fn label(&self, picture: &CVPixelBuffer) {
        let signal = signal(self.plan.matrix);
        // SAFETY: The keys are constant strings, each with one of its documented values.
        unsafe {
            for (key, value) in [
                (kCVImageBufferColorPrimariesKey, signal.primaries),
                (kCVImageBufferTransferFunctionKey, signal.transfer),
                (kCVImageBufferYCbCrMatrixKey, signal.matrix),
            ] {
                picture.set_attachment(key, value, CVAttachmentMode::ShouldPropagate);
            }
        }
    }

    fn menu(&mut self, overlay: &Overlay, picture: &CVPixelBuffer) -> Result<()> {
        let mut locked = Locked::new(picture)?;
        let [luma, chroma] = [locked.plane(0)?, locked.plane(1)?].map(|(base, stride, rows)| {
            // SAFETY: The picture is locked while the slices live, has `rows` rows of `stride`
            // bytes in each plane, and the planes do not overlap.
            let bytes = unsafe { std::slice::from_raw_parts_mut(base.as_ptr(), stride * rows) };
            panel::Plane { bytes, stride }
        });
        self.panel.draw(
            overlay,
            panel::Format {
                matrix: self.plan.matrix,
                full_range: self.plan.full_range,
                ten_bit: self.plan.ten_bit,
                yuv444: self.plan.yuv444,
            },
            luma,
            chroma,
        );
        Ok(())
    }

    /// A host-memory picture as the capture would give it.
    pub fn upload(&mut self, image: &GpuImage) -> Result<CFRetained<CVPixelBuffer>> {
        let size = (image.width, image.height);
        let pool = match &mut self.upload {
            Some((made_for, pool)) if *made_for == size => pool,
            other => {
                let pool = Pool::new(size.0, size.1, kCVPixelFormatType_32BGRA)?;
                &mut other.insert((size, pool)).1
            }
        };
        let buffer = pool.take()?;
        let source = image.readback()?;
        let locked = Locked::new(&buffer)?;
        let base = CVPixelBufferGetBaseAddress(locked.0).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRow(locked.0);
        let row = source.width as usize * 4;
        ensure!(!base.is_null() && stride >= row, "a picture without memory");
        for (y, line) in source
            .bytes
            .chunks_exact(source.stride)
            .enumerate()
            .take(size.1 as usize)
        {
            // SAFETY: The locked buffer has `size.1` rows of `stride` bytes, and a row fits.
            unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), base.add(y * stride), row) };
        }
        drop(locked);
        Ok(buffer)
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: The session is live, and transfers are synchronous: none is under way.
        unsafe { self.transfer.invalidate() };
    }
}
