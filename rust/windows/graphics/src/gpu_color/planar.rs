//! D3D11 three-plane Y, Cb, Cr texture allocation and compute conversion for
//! PyroWave. The D3D12 compute path allocates only the shared plane textures
//! through [`planar_textures`] and never compiles D3D11 conversion shaders;
//! [`PlanarConverter`] runs the single-pass `pyro_cs` compute shader on D3D11.

use super::*;

/// Planar conversion (`pyro_cs`) processes 2×2 pixel blocks (`targetSize / 2`)
/// for both 4:2:0 and 4:4:4 streams, so odd dimensions would silently truncate
/// the last column or row.
fn validate_planar_dimensions(config: &butterpollo_media_policy::rtsp::Negotiated) -> Result<()> {
    if config.width == 0
        || config.height == 0
        || !config.width.is_multiple_of(2)
        || !config.height.is_multiple_of(2)
    {
        bail!("planar GPU conversion requires nonzero even dimensions");
    }
    Ok(())
}

/// Dimensions and DXGI format of PyroWave's three shared plane textures.
fn planar_plane_layout(
    config: &butterpollo_media_policy::rtsp::Negotiated,
) -> ([(u32, u32); 3], DXGI_FORMAT) {
    let divisor = if config.yuv444 { 1 } else { 2 };
    let chroma = (config.width / divisor, config.height / divisor);
    let format = if config.ten_bit() {
        DXGI_FORMAT_R16_UNORM
    } else {
        DXGI_FORMAT_R8_UNORM
    };
    ([(config.width, config.height), chroma, chroma], format)
}

/// Allocates PyroWave's three shared Y, Cb and Cr plane textures without
/// compiling any D3D11 conversion shaders: the D3D12 compute path writes these
/// planes directly and only falls back to [`PlanarConverter`] if needed.
pub(crate) fn planar_textures(
    gpu: &Device,
    config: &butterpollo_media_policy::rtsp::Negotiated,
) -> Result<[Arc<ID3D11Texture2D>; 3]> {
    validate_planar_dimensions(config)?;
    let (sizes, format) = planar_plane_layout(config);
    let mut textures = Vec::with_capacity(3);
    // SAFETY: `gpu.device` is a live D3D11 device and each descriptor outlives
    // the call that reads it.
    unsafe {
        for (width, height) in sizes {
            let mut texture = None;
            gpu.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    // Unordered access for the conversion on the compute queue.
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0
                        | D3D11_BIND_RENDER_TARGET.0
                        | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
                    MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0
                        | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                        as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            textures.push(Arc::new(texture.context("no planar D3D11 texture")?));
        }
    }
    Ok(textures.try_into().ok().unwrap())
}

pub(crate) struct PlanarConverter {
    gpu: Device,
    /// The context's multithread lock, held across each conversion.
    pub(super) lock: ID3D11Multithread,
    constants: ID3D11Buffer,
    values: [u32; 20],
    dirty: bool,
    width: u32,
    height: u32,
    menu: menu::Menu,
    sources: SourceViews,
    compute: (ID3D11ComputeShader, [ID3D11UnorderedAccessView; 3]),
    #[cfg(test)]
    pub textures: [Arc<ID3D11Texture2D>; 3],
}

impl PlanarConverter {
    #[cfg(test)]
    pub fn new(
        gpu: &Device,
        config: &butterpollo_media_policy::rtsp::Negotiated,
        source: (u32, u32, Pixel),
    ) -> Result<Self> {
        let textures = planar_textures(gpu, config)?;
        Self::with_textures(gpu, config, source, textures)
    }

    /// Builds a D3D11 planar converter targeting existing shared `textures`
    /// using the single-pass `pyro_cs` compute shader.
    pub(crate) fn with_textures(
        gpu: &Device,
        config: &butterpollo_media_policy::rtsp::Negotiated,
        source: (u32, u32, Pixel),
        textures: [Arc<ID3D11Texture2D>; 3],
    ) -> Result<Self> {
        validate_planar_dimensions(config)?;
        validate_source(config, source)?;
        let mut values = constants(config, source, [100., 1.], None);
        values[11] = u32::from(config.yuv444);
        let (width, height) = config.coded_size();
        // SAFETY: `gpu.device` is a live D3D11 device, `compile` gets NUL-terminated names, and
        // every descriptor and the 80-byte `values` outlive the calls that read them.
        unsafe {
            let mut constants = None;
            gpu.device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 80,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: values.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut constants),
            )?;
            let mut shader = None;
            gpu.device.CreateComputeShader(
                &compile(b"pyro_cs\0", b"cs_5_0\0")?,
                None,
                Some(&mut shader),
            )?;
            let mut unordered = Vec::with_capacity(3);
            for texture in &textures {
                let mut view = None;
                gpu.device
                    .CreateUnorderedAccessView(texture.as_ref(), None, Some(&mut view))?;
                unordered.push(view.context("no planar UAV")?);
            }
            let compute = (
                shader.context("no planar compute shader")?,
                unordered.try_into().ok().unwrap(),
            );
            Ok(Self {
                gpu: gpu.clone(),
                lock: windows::core::Interface::cast(&gpu.context)?,
                constants: constants.context("no planar constant buffer")?,
                values,
                dirty: false,
                width,
                height,
                menu: Default::default(),
                sources: Default::default(),
                compute,
                #[cfg(test)]
                textures,
            })
        }
    }

    pub fn set_overlay(&mut self, overlay: Option<&crate::overlay::Overlay>) {
        self.menu.set(overlay);
    }

    #[cfg(test)]
    pub(crate) fn menu_counts(&self) -> (u64, u64) {
        (self.menu.uploads, self.menu.passes)
    }

    pub fn convert(&mut self, image: &GpuImage, luminance: [f32; 2]) -> Result<()> {
        set_luminance_values(&mut self.values, &mut self.dirty, luminance);
        let source = prepare_source_views(
            &self.gpu,
            &mut self.sources,
            &mut self.values,
            &mut self.dirty,
            image,
        )?;
        let menu = self
            .menu
            .prepare(&self.gpu, &self.values, [2, 2], b"pyro_menu_cs\0")?;
        // SAFETY: The context is held from Enter to Leave with no early return between, all bound
        // objects are on this device, and `values` is the buffer's 80 bytes.
        unsafe {
            let context = &self.gpu.context;
            let lock = &self.lock;
            lock.Enter();
            if self.dirty {
                context.UpdateSubresource(
                    &self.constants,
                    0,
                    None,
                    self.values.as_ptr().cast(),
                    0,
                    0,
                );
                self.dirty = false;
            }
            if let Some(menu) = &menu {
                menu.update(context);
            }
            let (shader, views) = &self.compute;
            context.CSSetShader(shader, None);
            context.CSSetShaderResources(0, Some(&source));
            context.CSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.CSSetUnorderedAccessViews(
                2,
                3,
                Some(views.each_ref().map(|v| Some(v.clone())).as_ptr()),
                None,
            );
            context.Dispatch(
                (self.width / 2).div_ceil(8),
                (self.height / 2).div_ceil(8),
                1,
            );
            if let Some(menu) = &menu {
                menu.dispatch(context);
            }
            context.CSSetUnorderedAccessViews(2, 3, Some([None, None, None].as_ptr()), None);
            context.CSSetShaderResources(0, Some(&[None, None]));
            context.CSSetShader(None, None);
            lock.Leave();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_layout_and_validation_match_420_444_and_bit_depth() {
        let hdr_420 = butterpollo_media_policy::rtsp::Negotiated {
            width: 1920,
            height: 1080,
            codec: 3,
            hdr: true,
            ..Default::default()
        };
        assert!(validate_dimensions(&hdr_420).is_ok());
        assert!(validate_planar_dimensions(&hdr_420).is_ok());
        assert_eq!(
            planar_plane_layout(&hdr_420),
            (
                [(1920, 1080), (960, 540), (960, 540)],
                DXGI_FORMAT_R16_UNORM
            )
        );

        let sdr_444 = butterpollo_media_policy::rtsp::Negotiated {
            width: 1920,
            height: 1080,
            codec: 3,
            yuv444: true,
            ..Default::default()
        };
        assert!(validate_dimensions(&sdr_444).is_ok());
        assert!(validate_planar_dimensions(&sdr_444).is_ok());
        assert_eq!(
            planar_plane_layout(&sdr_444),
            (
                [(1920, 1080), (1920, 1080), (1920, 1080)],
                DXGI_FORMAT_R8_UNORM
            )
        );

        let sdr_10bit = butterpollo_media_policy::rtsp::Negotiated {
            width: 1280,
            height: 720,
            codec: 3,
            sdr_10bit: true,
            ..Default::default()
        };
        assert_eq!(
            planar_plane_layout(&sdr_10bit),
            ([(1280, 720), (640, 360), (640, 360)], DXGI_FORMAT_R16_UNORM)
        );

        // Zero or odd 4:2:0 dimensions are rejected; odd non-planar 4:4:4 passes
        // (`yuv444_ayuv` / `yuv444_planes_cs`), while planar `pyro_cs` processes
        // 2×2 blocks (`targetSize / 2`) and must reject odd 4:4:4 width or height.
        let zero = butterpollo_media_policy::rtsp::Negotiated {
            width: 0,
            height: 1080,
            ..Default::default()
        };
        assert!(validate_dimensions(&zero).is_err());
        assert!(validate_planar_dimensions(&zero).is_err());

        let odd_420 = butterpollo_media_policy::rtsp::Negotiated {
            width: 1921,
            height: 1080,
            ..Default::default()
        };
        assert!(validate_dimensions(&odd_420).is_err());
        assert!(validate_planar_dimensions(&odd_420).is_err());

        let odd_width_444 = butterpollo_media_policy::rtsp::Negotiated {
            width: 1921,
            height: 1080,
            yuv444: true,
            ..Default::default()
        };
        assert!(validate_dimensions(&odd_width_444).is_ok());
        assert!(validate_planar_dimensions(&odd_width_444).is_err());

        let odd_height_444 = butterpollo_media_policy::rtsp::Negotiated {
            width: 1920,
            height: 1081,
            yuv444: true,
            ..Default::default()
        };
        assert!(validate_dimensions(&odd_height_444).is_ok());
        assert!(validate_planar_dimensions(&odd_height_444).is_err());

        // SDR accepts BGRA8 and scRGB FP16, and PQ10 only tone-mapped.
        assert!(validate_source(&sdr_444, (1920, 1080, Pixel::Bgra8)).is_ok());
        assert!(validate_source(&sdr_444, (1920, 1080, Pixel::RgbaF16)).is_ok());
        assert!(validate_source(&sdr_444, (1920, 1080, Pixel::Rgba10Pq)).is_err());
        let tone_mapped = butterpollo_media_policy::rtsp::Negotiated {
            sdr_tone_map: true,
            ..sdr_444.clone()
        };
        assert!(validate_source(&tone_mapped, (1920, 1080, Pixel::Rgba10Pq)).is_ok());
        assert!(validate_source(&hdr_420, (1920, 1080, Pixel::Rgba10Pq)).is_ok());

        // Luminance dirty flag tracks changes accurately.
        let mut values = constants(&hdr_420, (1920, 1080, Pixel::RgbaF16), [100., 1.], None);
        let mut dirty = false;
        set_luminance_values(&mut values, &mut dirty, [100., 1.]);
        assert!(!dirty);
        set_luminance_values(&mut values, &mut dirty, [240., 1.]);
        assert!(dirty);
        assert_eq!(values[9], 3.0f32.to_bits());
    }
}
