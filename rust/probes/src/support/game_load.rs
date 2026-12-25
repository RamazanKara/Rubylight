//! A load like a game's for the graphics card: a heavy full-screen pixel shader drawn to an
//! offscreen target, uncapped or at a frame rate.
use super::hlsl;
use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::{
    Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
    },
    Direct3D11::*,
    Dxgi::{Common::*, IDXGIAdapter},
};

const SHADER: &str = r#"
cbuffer Frame : register(b0) { uint frame; uint iterations; uint pad0; uint pad1; };
float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 picture(float4 p : SV_Position) : SV_Target {
    float3 c = float3(p.xy / 2048.0, frame * 0.001);
    [loop] for (uint i = 0; i < iterations; i++) {
        c = frac(sin(c * 12.9898 + c.yzx * 78.233) * 43758.5453);
    }
    return float4(c, 1);
}
"#;

/// How heavy the load is.
pub(crate) struct Load {
    /// Shader rounds of a picture, shared by its draws.
    pub(crate) iterations: u32,
    /// Pictures a second; None draws as many as the card can.
    pub(crate) fps: Option<f64>,
    /// A game's picture is many draws.
    pub(crate) draws: u32,
}

/// Draws for `time` on `adapter` (None: the first one) and calls `drawn` with the milliseconds
/// of every finished picture; it may end the load early by returning false.
pub(crate) fn run(
    adapter: Option<&IDXGIAdapter>,
    time: Duration,
    load: &Load,
    mut drawn: impl FnMut(f64) -> bool,
) -> Result<()> {
    let draws = load.draws.max(1);
    // SAFETY: plain D3D11 calls on objects this function creates and keeps alive; every pointer
    // passed is to a live local.
    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            adapter,
            if adapter.is_some() {
                D3D_DRIVER_TYPE_UNKNOWN
            } else {
                D3D_DRIVER_TYPE_HARDWARE
            },
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.context("no device for the load")?;
        let context = context.context("no context for the load")?;
        let (width, height) = (2560u32, 1440u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let mut view = None;
        device.CreateRenderTargetView(
            &texture.context("no target for the load")?,
            None,
            Some(&mut view),
        )?;
        let vs = hlsl::compile("load", SHADER, c"vertex", c"vs_5_0")?;
        let ps = hlsl::compile("load", SHADER, c"picture", c"ps_5_0")?;
        let (mut vertex, mut pixel) = (None, None);
        device.CreateVertexShader(&vs, None, Some(&mut vertex))?;
        device.CreatePixelShader(&ps, None, Some(&mut pixel))?;
        let buffer_desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut constants = None;
        device.CreateBuffer(&buffer_desc, None, Some(&mut constants))?;
        let constants = constants.context("no constants for the load")?;
        let query_desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let mut done = None;
        device.CreateQuery(&query_desc, Some(&mut done))?;
        let done = done.context("no query for the load")?;
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(vertex.as_ref(), None);
        context.PSSetShader(pixel.as_ref(), None);
        context.PSSetConstantBuffers(0, Some(&[Some(constants.clone())]));
        context.OMSetRenderTargets(Some(&[view.clone()]), None);
        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: width as f32,
            Height: height as f32,
            MaxDepth: 1.,
            ..Default::default()
        }]));
        let end = Instant::now() + time;
        let mut frame = 0u32;
        let mut due = Instant::now();
        while Instant::now() < end {
            if let Some(fps) = load.fps {
                while Instant::now() < due {
                    std::thread::sleep(Duration::from_micros(200));
                }
                due += Duration::from_secs_f64(1. / fps);
            }
            let values = [frame, (load.iterations / draws).max(1), 0, 0];
            context.UpdateSubresource(&constants, 0, None, values.as_ptr().cast(), 0, 0);
            let began = Instant::now();
            for _ in 0..draws {
                context.Draw(3, 0);
            }
            context.End(&done);
            context.Flush();
            // A game keeps at most a frame or two queued.
            loop {
                let mut finished = windows::core::BOOL(0);
                context.GetData(
                    &done,
                    Some((&mut finished as *mut windows::core::BOOL).cast()),
                    4,
                    0,
                )?;
                if finished.as_bool() {
                    break;
                }
                std::thread::yield_now();
            }
            if !drawn(began.elapsed().as_secs_f64() * 1000.) {
                break;
            }
            frame = frame.wrapping_add(1);
        }
    }
    Ok(())
}
