//! Left-sited HDR 4:2:0 from ScreenCaptureKit's full-resolution PQ planes.

use anyhow::{Context, Result, ensure};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_video::{
    CVMetalTexture, CVMetalTextureCache, CVMetalTextureGetTexture, CVPixelBuffer,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetWidthOfPlane, kCVMetalTextureUsage,
};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue,
    MTLComputeCommandEncoder, MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDevice,
    MTLLibrary, MTLPixelFormat, MTLSize, MTLTextureUsage,
};
use std::{
    ptr::{NonNull, null_mut},
    sync::{Once, OnceLock},
};

struct Pipeline {
    state: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    video_luma: [u16; 1024],
}
static PIPELINE: OnceLock<Result<Pipeline>> = OnceLock::new();

pub(super) struct Filter {
    cache: CFRetained<CVMetalTextureCache>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: &'static Pipeline,
}

fn compile() -> Result<Pipeline> {
    let device = MTLCreateSystemDefaultDevice().context("no Metal device")?;
    let source = NSString::from_str(include_str!("chroma.metal"));
    let library = device
        .newLibraryWithSource_options_error(&source, None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let function = library
        .newFunctionWithName(&NSString::from_str("subsample"))
        .context("missing HDR filter")?;
    let pipeline = device
        .newComputePipelineStateWithFunction_error(&function)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(Pipeline {
        state: pipeline,
        video_luma: video_luma()?,
    })
}

/// Use this Mac's full-to-video range rounding. Even a one-code change in
/// luma when the filter becomes ready would affect every pixel of a film.
fn video_luma() -> Result<[u16; 1024]> {
    use super::{
        Locked, Pool, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
        kCVPixelFormatType_444YpCbCr10BiPlanarFullRange, new_transfer,
    };
    let ramp = Pool::new(1024, 16, kCVPixelFormatType_444YpCbCr10BiPlanarFullRange)?.take()?;
    let output = Pool::new(1024, 16, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange)?.take()?;
    let mut locked = Locked::new(&ramp)?;
    for plane in 0..2 {
        let (base, stride, rows) = locked.plane(plane)?;
        for row in 0..rows {
            // SAFETY: Each row of the locked ramp has stride writable bytes.
            let line = unsafe {
                std::slice::from_raw_parts_mut(
                    base.as_ptr().add(row * stride).cast::<u16>(),
                    stride / 2,
                )
            };
            for (x, sample) in line.iter_mut().enumerate() {
                *sample = if plane == 0 {
                    (x as u16) << 6
                } else {
                    512 << 6
                };
            }
        }
    }
    drop(locked);
    let transfer = new_transfer()?;
    // SAFETY: The images are live and unshared during the synchronous transfer.
    let status = unsafe { transfer.transfer_image(&ramp, &output) };
    ensure!(status == 0, "HDR luma conversion failed ({status})");
    let mut locked = Locked::new(&output)?;
    let (base, stride, rows) = locked.plane(0)?;
    ensure!(rows > 0 && stride >= 2048, "short HDR luma ramp");
    // SAFETY: The first row contains all 1024 16-bit samples and remains locked.
    Ok(unsafe { base.as_ptr().cast::<[u16; 1024]>().read_unaligned() })
}

/// The first compilation can take 200 ms. Use the usual transfer while it runs.
pub(super) fn prepare() {
    static START: Once = Once::new();
    START.call_once(|| {
        let launched = std::thread::Builder::new()
            .name("HDR colour".into())
            .spawn(|| {
                objc2::rc::autoreleasepool(|_| {
                    let _ = PIPELINE.get_or_init(compile);
                });
            });
        if let Err(error) = launched {
            let _ = PIPELINE.set(Err(error.into()));
        }
    });
}

impl Filter {
    pub fn ready() -> Result<Option<Self>> {
        let Some(pipeline) = PIPELINE.get() else {
            return Ok(None);
        };
        let pipeline = pipeline.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
        let device = pipeline.state.device();
        let queue = device.newCommandQueue().context("no Metal queue")?;
        let mut cache = null_mut();
        // SAFETY: CoreVideo returns a retained cache for this device.
        let cache = unsafe {
            let status =
                CVMetalTextureCache::create(None, None, &device, None, NonNull::from(&mut cache));
            ensure!(status == 0, "Metal texture cache error {status}");
            CFRetained::from_raw(NonNull::new(cache).context("no texture cache")?)
        };
        Ok(Some(Self {
            cache,
            queue,
            pipeline,
        }))
    }

    fn plane(
        &self,
        image: &CVPixelBuffer,
        index: usize,
        usage: MTLTextureUsage,
    ) -> Result<CFRetained<CVMetalTexture>> {
        let format = if index == 0 {
            MTLPixelFormat::R16Uint
        } else {
            MTLPixelFormat::RG16Uint
        };
        let mut plane = null_mut();
        // SAFETY: Both formats store 10-bit codes in 16-bit components. The caller
        // keeps the image and the returned +1 texture alive through completion.
        unsafe {
            let attributes = CFDictionary::<CFString, CFType>::from_slices(
                &[kCVMetalTextureUsage],
                &[&CFNumber::new_i64(usage.bits() as i64)],
            );
            let status = CVMetalTextureCache::create_texture_from_image(
                None,
                &self.cache,
                image,
                Some(attributes.as_opaque()),
                format,
                CVPixelBufferGetWidthOfPlane(image, index),
                CVPixelBufferGetHeightOfPlane(image, index),
                index,
                NonNull::from(&mut plane),
            );
            ensure!(status == 0, "Metal plane {index} error {status}");
            Ok(CFRetained::from_raw(
                NonNull::new(plane).context("no texture")?,
            ))
        }
    }

    pub fn run(&self, source: &CVPixelBuffer, output: &CVPixelBuffer, full: bool) -> Result<()> {
        let read = MTLTextureUsage::ShaderRead;
        let write = MTLTextureUsage::ShaderWrite;
        let planes = [
            self.plane(source, 0, read)?,
            self.plane(source, 1, read)?,
            self.plane(output, 0, write)?,
            self.plane(output, 1, write)?,
        ];
        let textures = planes
            .each_ref()
            .map(|plane| CVMetalTextureGetTexture(plane));
        let [Some(y), Some(uv), Some(out_y), Some(out_uv)] = textures else {
            anyhow::bail!("no Metal texture");
        };
        let command = self
            .queue
            .commandBuffer()
            .context("no Metal command buffer")?;
        let pass = command
            .computeCommandEncoder()
            .context("no Metal compute encoder")?;
        pass.setComputePipelineState(&self.pipeline.state);
        for (index, texture) in [y, uv, out_y, out_uv].iter().enumerate() {
            // SAFETY: The kernel declares these four textures in the same order.
            unsafe { pass.setTexture_atIndex(Some(texture), index) };
        }
        let full = u32::from(full);
        let luma = &self.pipeline.video_luma;
        // SAFETY: Metal copies both arguments before returning. They match
        // the kernel's uint and 1024-entry table of unsigned shorts.
        unsafe {
            pass.setBytes_length_atIndex(NonNull::from(&full).cast(), size_of_val(&full), 0);
            pass.setBytes_length_atIndex(NonNull::from(luma).cast(), size_of_val(luma), 1);
        }
        // Older GPUs need whole groups. The shader clips the last group to the UV plane.
        let groups = MTLSize {
            width: CVPixelBufferGetWidthOfPlane(output, 1).div_ceil(16),
            height: CVPixelBufferGetHeightOfPlane(output, 1).div_ceil(8),
            depth: 1,
        };
        pass.dispatchThreadgroups_threadsPerThreadgroup(
            groups,
            MTLSize {
                width: 16,
                height: 8,
                depth: 1,
            },
        );
        pass.endEncoding();
        command.commit();
        command.waitUntilCompleted();
        drop(planes);
        self.cache.flush(0);
        ensure!(
            command.status() == MTLCommandBufferStatus::Completed,
            "Metal HDR conversion failed"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::{
        convert::{Locked, Pool},
        plan::Plan,
        session::Session,
    };
    use objc2_core_video::{
        kCVPixelFormatType_420YpCbCr10BiPlanarFullRange as FULL,
        kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange as VIDEO,
        kCVPixelFormatType_444YpCbCr10BiPlanarFullRange as SOURCE,
    };

    #[test]
    fn coloured_strokes_on_either_row_reach_the_left_sited_sample() -> Result<()> {
        // Skip virtual Macs without the accelerated 4K mode.
        let stream = butterpollo_media_policy::rtsp::Negotiated {
            width: 3840,
            height: 2160,
            codec: 1,
            fps: 60,
            bitrate_kbps: 64000,
            ..Default::default()
        };
        let plan = Plan::new(&stream, &Default::default())?;
        if Session::open(&plan, false).is_err() || MTLCreateSystemDefaultDevice().is_none() {
            return Ok(());
        }
        let _ = PIPELINE.get_or_init(compile);
        let filter = Filter::ready()?.unwrap();
        let source = Pool::new(66, 18, SOURCE)?.take()?;
        let mut locked = Locked::new(&source)?;
        for plane in 0..2 {
            let (base, stride, rows) = locked.plane(plane)?;
            for y in 0..rows {
                // SAFETY: Each row of the locked test surface has stride writable bytes.
                let row = unsafe {
                    std::slice::from_raw_parts_mut(
                        base.as_ptr().add(y * stride).cast::<u16>(),
                        stride / 2,
                    )
                };
                if plane == 0 {
                    row.fill(520 << 6);
                } else {
                    row.fill(512 << 6);
                    // An even column on top, then an odd one on the bottom.
                    let at = if y.is_multiple_of(2) { 10 } else { 19 };
                    row[at * 2..at * 2 + 2].copy_from_slice(&[700 << 6, 400 << 6]);
                }
            }
        }
        drop(locked);
        // BT.2020 PQ in linear light. The centre has weight 1/4 and
        // either neighbour 1/8, including on the other row.
        for (format, centre, side) in [
            (VIDEO, [605, 491], [577, 500]),
            (FULL, [618, 488], [587, 498]),
        ] {
            let output = Pool::new(66, 18, format)?.take()?;
            filter.run(&source, &output, format == FULL)?;
            let mut locked = Locked::new(&output)?;
            let (base, stride, rows) = locked.plane(1)?;
            // SAFETY: The bottom-right sample is in the last, partial thread group.
            let last = unsafe {
                base.as_ptr()
                    .add((rows - 1) * stride)
                    .cast::<u16>()
                    .add(64)
                    .read()
            };
            assert_eq!(last >> 6, 512);
            // SAFETY: The first row of the locked UV plane has stride readable bytes.
            let uv = unsafe { std::slice::from_raw_parts(base.as_ptr().cast::<u16>(), stride / 2) };
            for (at, expected) in [
                (8, [512, 512]),
                (10, centre),
                (18, side),
                (20, side),
                (22, [512, 512]),
            ] {
                for (got, want) in uv[at..at + 2].iter().zip(expected) {
                    assert!(
                        (got >> 6).abs_diff(want) <= 1,
                        "column {at}: {} vs {want}",
                        got >> 6
                    );
                }
            }
        }
        Ok(())
    }
}
