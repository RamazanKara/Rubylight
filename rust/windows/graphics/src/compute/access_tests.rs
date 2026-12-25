//! Shared textures without simultaneous access: every kind of reader gets the pixels, also while
//! another one reads, whoever wrote them.
use super::*;
use crate::capture::{Device, GpuImage, GpuPool, Image, Pixel};
use windows::Win32::Graphics::Direct3D11::ID3D11Device1;

/// Large enough to be kept compressed, and no multiple of a tile.
const WIDTH: u32 = 1366;
const HEIGHT: u32 = 771;

/// Flat areas, which compress, beside noise, which doesn't. Half floats stay finite.
fn picture(pixel: Pixel, seed: u32) -> Image {
    let size = if pixel == Pixel::RgbaF16 { 8 } else { 4 };
    let mut bytes = Vec::with_capacity((WIDTH * HEIGHT) as usize * size);
    let mut noise = seed;
    for at in 0..WIDTH * HEIGHT {
        let (x, y) = (at % WIDTH, at / WIDTH);
        for _ in 0..size / 2 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let flat = (x / 200 + y / 200 + seed) & 1 == 0;
            let value = if flat { 0x3000 + seed } else { noise >> 18 };
            bytes.extend_from_slice(&(value as u16).to_le_bytes());
        }
    }
    Image {
        width: WIDTH,
        height: HEIGHT,
        stride: WIDTH as usize * size,
        bytes,
        captured: std::time::Instant::now(),
        pixel,
    }
}

/// Copy as the display driver does: a compute queue, back to `COMMON` on the same list where the
/// texture doesn't get there by itself, then the fence. The caller keeps what it returns until
/// `fence` has reached `value`.
fn copy(
    compute: &Compute,
    fence: &ID3D12Fence,
    value: u64,
    [to, from]: [&ID3D12Resource; 2],
    access: Access,
) -> Result<impl Sized + use<>> {
    // SAFETY: live objects of one device; the caller keeps the list and textures until it ended.
    unsafe {
        let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        let allocator: ID3D12CommandAllocator = compute.device.CreateCommandAllocator(kind)?;
        let list: ID3D12GraphicsCommandList = compute
            .device
            .CreateCommandList(0, kind, &allocator, None)?;
        list.CopyResource(to, from);
        if access == Access::InTurns {
            let mut barriers = [transition(
                to,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COMMON,
            )];
            list.ResourceBarrier(&barriers);
            drop_barriers(&mut barriers);
        }
        list.Close()?;
        let run: ID3D12CommandList = list.cast()?;
        compute.queue.ExecuteCommandLists(&[Some(run.clone())]);
        compute.queue.Signal(fence, value)?;
        Ok((allocator, run, to.clone(), from.clone()))
    }
}

#[test]
#[ignore = "requires native D3D11/D3D12 sharing"]
fn every_reader_gets_the_pixels_of_a_texture_used_in_turns() -> Result<()> {
    let gpu = Device::new("")?;
    let compute = Compute::for_device(&gpu.device)?;
    let device: ID3D11Device1 = gpu.device.cast()?;
    // SAFETY: plain creation on the live device.
    let fence: ID3D12Fence = unsafe { compute.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
    let mut value = 0;
    for access in [Access::InTurns, Access::Simultaneous] {
        for pixel in [Pixel::Bgra8, Pixel::RgbaF16] {
            let what = format!("{access:?} {pixel:?}");
            let share = || compute.share_texture(&device, WIDTH, HEIGHT, format(pixel), access);
            let (ring, _ring) = share()?;
            let (second, _second) = share()?;
            let mut pool = GpuPool::default();
            for round in 0..6 {
                let expected = picture(pixel, round + 1);
                let source = GpuImage::upload_settled(&gpu, &expected)?;
                let [to, next] = [compute.open(&ring)?, compute.open(&second)?];
                value += 1;
                let write = if round % 3 == 2 {
                    // A display on D3D11 writes with its own device.
                    // SAFETY: live textures of one size and format on this device.
                    unsafe { gpu.context.CopyResource(&ring, &*source.texture) };
                    let written = pool.copy(&gpu, &ring, None)?.context("a free texture")?;
                    anyhow::ensure!(
                        written.readback(&mut None)?.bytes == expected.bytes,
                        "{what}"
                    );
                    None
                } else {
                    let from = compute.open(&source.texture)?;
                    let write = copy(&compute, &fence, value, [&to, &from], access)?;
                    wait_fence(&fence, value)?;
                    Some(write)
                };
                // Both at once: this queue is still reading when D3D11 begins to.
                value += 1;
                let read = copy(&compute, &fence, value, [&next, &to], access)?;
                let image = pool.copy(&gpu, &ring, None)?.context("a free texture")?;
                let seen = image.readback(&mut None)?;
                wait_fence(&fence, value)?;
                drop((write, read));
                anyhow::ensure!(seen.bytes == expected.bytes, "{what} {round}: D3D11");
                let image = pool.copy(&gpu, &second, None)?.context("a free texture")?;
                let seen = image.readback(&mut None)?;
                anyhow::ensure!(seen.bytes == expected.bytes, "{what} {round}: D3D12");
            }
            compute.forget(&ring);
            compute.forget(&second);
        }
    }
    Ok(())
}
