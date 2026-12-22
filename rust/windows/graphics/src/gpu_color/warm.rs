//! The conversion's shaders, kept with the D3D11 device they were made on, and one conversion run
//! ahead of a stream.
//!
//! A graphics driver translates a shader again for every object made from it. Intel's driver for the
//! UHD 620 takes about ten seconds for `yuv420_cs`, longer than a client waits for its first
//! picture (#257). So one device makes each shader once, however many encoders open on it, and
//! [`warm`] makes the driver do that work while the launch is still being answered.

use super::{Converter, compile};
use crate::capture::{Device, GpuImage, Pixel};
use anyhow::{Context, Result, bail};
use butterpollo_media_policy::rtsp::Negotiated;
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};

/// The compute shaders of one D3D11 device by entry point. [`Device`] holds it, never the D3D11
/// device itself: a shader keeps its device alive, and the two would never be freed.
#[derive(Default)]
pub(crate) struct Shaders {
    kept: Mutex<Vec<(&'static [u8], ID3D11ComputeShader)>>,
    /// [`Device::expect_menu`]: here because every copy of the device shares it.
    menu_expected: AtomicBool,
}

impl Shaders {
    pub(crate) fn expect_menu(&self, expected: bool) {
        self.menu_expected.store(expected, Ordering::Relaxed);
    }
    pub(crate) fn menu_expected(&self) -> bool {
        self.menu_expected.load(Ordering::Relaxed)
    }
    /// The shader for `entry`, made on `device` the first time. The lock is held meanwhile, so
    /// that a second encoder waits for the driver's translation instead of asking for another.
    pub(super) fn compute(
        &self,
        device: &ID3D11Device,
        entry: &'static [u8],
    ) -> Result<ID3D11ComputeShader> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, shader)) = kept.iter().find(|(name, _)| *name == entry) {
            return Ok(shader.clone());
        }
        let shader = make(device, entry)?;
        kept.push((entry, shader.clone()));
        Ok(shader)
    }
    /// Makes the shader for `entry` unless it is there. The lock is free meanwhile: an encoder
    /// that opens in that time must not wait for a shader it does not need.
    pub(super) fn make_ahead(&self, device: &ID3D11Device, entry: &'static [u8]) -> Result<()> {
        let kept = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept().iter().any(|(name, _)| *name == entry) {
            return Ok(());
        }
        let shader = make(device, entry)?;
        let mut kept = kept();
        if !kept.iter().any(|(name, _)| *name == entry) {
            kept.push((entry, shader));
        }
        Ok(())
    }
}

fn make(device: &ID3D11Device, entry: &'static [u8]) -> Result<ID3D11ComputeShader> {
    let mut shader = None;
    // SAFETY: `device` is live, the entry points are NUL-terminated and the bytecode outlives
    // the call that reads it.
    unsafe {
        device.CreateComputeShader(&compile(entry, b"cs_5_0\0")?, None, Some(&mut shader))?;
    }
    shader.context("no compute shader")
}

/// What a conversion made ahead of its stream took, by the call that waited.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Warmed {
    /// Making the converter, with its shader.
    pub shader: Duration,
    /// Binding, dispatching and flushing.
    pub dispatch: Duration,
    /// Until the GPU was done.
    pub finish: Duration,
}

/// The picture converted by [`warm`]: small, because the driver's translation does not depend on
/// the size.
const SIDE: u32 = 64;

/// Converts one black picture on `gpu` the way a stream does, 10-bit too when `ten_bit`, and waits
/// up to `limit` for the GPU. `gpu` keeps the shader for the stream's own converter.
pub(crate) fn warm(gpu: &Device, ten_bit: bool, limit: Duration) -> Result<Warmed> {
    let mut texture = None;
    // SAFETY: the device is live, the descriptor and the out-parameter outlive the call.
    unsafe {
        gpu.device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: SIDE,
                Height: SIDE,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut texture),
        )?;
    }
    let texture = Arc::new(texture.context("no picture to convert ahead")?);
    let image = GpuImage::from_texture(gpu.clone(), texture, SIDE, SIDE, Pixel::Bgra8, None);
    let mut warmed = Warmed {
        shader: Duration::ZERO,
        dispatch: Duration::ZERO,
        finish: Duration::ZERO,
    };
    for hdr in [false, true] {
        if hdr && !ten_bit {
            break;
        }
        let stream = Negotiated {
            width: SIDE,
            height: SIDE,
            fps: 60,
            codec: 1,
            hdr,
            ..Default::default()
        };
        let began = Instant::now();
        let mut converter = Converter::new(gpu, &stream, (SIDE, SIDE, Pixel::Bgra8))?;
        warmed.shader += began.elapsed();
        let began = Instant::now();
        converter.convert(&image)?;
        warmed.dispatch += began.elapsed();
        let began = Instant::now();
        finished(gpu, limit)?;
        warmed.finish += began.elapsed();
    }
    Ok(warmed)
}

/// Waits until the GPU has done what `gpu`'s context was given.
pub(crate) fn finished(gpu: &Device, limit: Duration) -> Result<()> {
    let deadline = Instant::now() + limit;
    // SAFETY: the query is made on and read through the live device and context, and `done` is a
    // live BOOL of the size passed.
    unsafe {
        let mut query = None;
        gpu.device.CreateQuery(
            &D3D11_QUERY_DESC {
                Query: D3D11_QUERY_EVENT,
                MiscFlags: 0,
            },
            Some(&mut query),
        )?;
        let query: ID3D11Query = query.context("no event query")?;
        gpu.context.End(&query);
        loop {
            let mut done = windows::core::BOOL(0);
            gpu.context.GetData(
                &query,
                Some((&raw mut done).cast()),
                size_of::<windows::core::BOOL>() as u32,
                0,
            )?;
            if done.as_bool() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!("the GPU did not finish the conversion made ahead");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// What the runtime and the driver say about keeping translated shaders, for the log: a host that
/// translates the same shader for seconds again and again has no cache that works.
pub(crate) fn shader_cache(device: &ID3D11Device) -> String {
    let mut found = D3D11_FEATURE_DATA_SHADER_CACHE::default();
    // SAFETY: the device is live and `found` is the structure this feature fills, with its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D11_FEATURE_SHADER_CACHE,
            (&raw mut found).cast(),
            size_of::<D3D11_FEATURE_DATA_SHADER_CACHE>() as u32,
        )
    };
    if asked.is_err() {
        return "unknown".into();
    }
    let has = |flag: D3D11_SHADER_CACHE_SUPPORT_FLAGS| found.SupportFlags & flag.0 as u32 != 0;
    match (
        has(D3D11_SHADER_CACHE_SUPPORT_AUTOMATIC_INPROC_CACHE),
        has(D3D11_SHADER_CACHE_SUPPORT_AUTOMATIC_DISK_CACHE),
    ) {
        (true, true) => "memory and disk",
        (true, false) => "memory",
        (false, true) => "disk",
        (false, false) => "none",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::Interface;

    /// Whether `gpu` has the 10-bit texture a converter draws HDR into. Windows Server 2022, which
    /// GitHub tests on, draws in software without one.
    fn has_ten_bit(gpu: &Device) -> bool {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 128,
            Height: 128,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_P010,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0
                | D3D11_BIND_SHADER_RESOURCE.0
                | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
            ..Default::default()
        };
        let mut made = None;
        // SAFETY: the device and the description are live, and `made` takes the texture.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut made)) }.is_ok()
    }

    #[test]
    fn every_converter_of_a_device_uses_the_shader_made_first() -> Result<()> {
        let gpu = Device::warp_for_test()?;
        let ten_bit = has_ten_bit(&gpu);
        warm(&gpu, ten_bit, Duration::from_secs(30))?;
        let made = gpu.shaders.compute(&gpu.device, b"yuv420_cs\0")?.as_raw();
        // A stream's encoder holds a clone of the capture's device; 8 and 10 bit share one entry.
        for hdr in [false, true].into_iter().filter(|hdr| !hdr || ten_bit) {
            let stream = Negotiated {
                width: 128,
                height: 128,
                fps: 60,
                codec: 1,
                hdr,
                ..Default::default()
            };
            let converter = Converter::new(&gpu.clone(), &stream, (128, 128, Pixel::Bgra8))?;
            assert_eq!(converter.compute.as_raw(), made, "hdr {hdr}");
        }
        assert_eq!(gpu.shaders.kept.lock().unwrap().len(), 1);
        // Neither does a converter remade with the menu open ask for the menu's shader again.
        for _ in 0..2 {
            let mut menu = crate::gpu_color::menu::Menu::default();
            menu.set(Some(&crate::overlay::Overlay::new(
                1,
                [0, 0],
                [32, 32],
                1,
                vec![0; 32 * 32 * 4].into(),
            )));
            let mut values = [0; 20];
            values[2..4].fill(128);
            menu.prepare(&gpu, &values, [2, 2], b"yuv420_menu_cs\0")?;
            assert_eq!(gpu.shaders.kept.lock().unwrap().len(), 2);
        }
        Ok(())
    }

    #[test]
    fn the_menus_shader_is_made_before_the_menu_opens() -> Result<()> {
        const ENTRY: &[u8] = b"yuv420_menu_cs\0";
        let gpu = Device::warp_for_test()?;
        let made = || gpu.shaders.kept.lock().unwrap().len();
        let mut menu = crate::gpu_color::menu::Menu::default();
        let mut values = [0; 20];
        values[2..4].fill(128);
        let closed = |menu: &mut crate::gpu_color::menu::Menu, pictures| -> Result<()> {
            for _ in 0..pictures {
                menu.prepare(&gpu, &values, [2, 2], ENTRY)?;
            }
            menu.wait_for(ENTRY);
            Ok(())
        };
        // Never while the menu is off, however long the stream runs.
        closed(&mut menu, 3 * crate::compute::MAKE_MENU_AFTER)?;
        assert_eq!(made(), 0);
        assert!(menu.making.is_none(), "and no thread for it");
        // Turned on in the console: with the next picture.
        gpu.clone().expect_menu(true);
        closed(&mut menu, 1)?;
        assert_eq!(made(), 1);
        // A stream that starts with it on makes it, but not beside its first pictures.
        let gpu = Device::warp_for_test()?;
        gpu.expect_menu(true);
        let mut menu = crate::gpu_color::menu::Menu::default();
        for _ in 0..crate::compute::MAKE_MENU_AFTER {
            menu.prepare(&gpu, &values, [2, 2], ENTRY)?;
        }
        menu.wait_for(ENTRY);
        assert_eq!(gpu.shaders.kept.lock().unwrap().len(), 0);
        menu.prepare(&gpu, &values, [2, 2], ENTRY)?;
        menu.wait_for(ENTRY);
        assert_eq!(gpu.shaders.kept.lock().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn shaders_go_with_their_device() -> Result<()> {
        let gpu = Device::warp_for_test()?;
        warm(&gpu, false, Duration::from_secs(30))?;
        let shaders = Arc::downgrade(&gpu.shaders);
        let clone = gpu.clone();
        drop(gpu);
        assert!(shaders.upgrade().is_some(), "an encoder still uses them");
        drop(clone);
        assert!(shaders.upgrade().is_none());
        // Another device never gets this one's shader.
        let (one, other) = (Device::warp_for_test()?, Device::warp_for_test()?);
        let shader = |gpu: &Device| gpu.shaders.compute(&gpu.device, b"yuv420_cs\0");
        assert_ne!(shader(&one)?.as_raw(), shader(&other)?.as_raw());
        Ok(())
    }
}
