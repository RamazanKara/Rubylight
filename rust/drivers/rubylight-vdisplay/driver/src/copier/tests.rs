//! Copies on a real device (Windows' software one where the PC has no graphics card), with the
//! D3D12 debug layer watching the texture states wherever Windows has it installed.
use super::*;
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

const QUEUES: [CopyQueue; 2] = [CopyQueue::Compute, CopyQueue::Copy];
/// Rows that don't fill their pitch, and no multiple of a tile.
const WIDTH: u32 = 1366;
const HEIGHT: u32 = 771;
/// As the host shares a ring texture (`share_texture` in `rust/windows/graphics`), since 8.1.4.
const IN_TURNS: D3D12_RESOURCE_FLAGS = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
/// As an older host does.
const RING: D3D12_RESOURCE_FLAGS = D3D12_RESOURCE_FLAGS(
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS.0,
);

/// The debug layer goes on once and before the first device: later it would remove that one.
fn device() -> ID3D12Device {
    static LAYER: OnceLock<bool> = OnceLock::new();
    LAYER.get_or_init(|| {
        let mut debug: Option<ID3D12Debug> = None;
        // SAFETY: the out pointer is a live local.
        let found = unsafe { D3D12GetDebugInterface(&mut debug) };
        match (found, debug) {
            (Ok(()), Some(debug)) => {
                // SAFETY: a plain switch before the first device of this process.
                unsafe { debug.EnableDebugLayer() };
                true
            }
            _ => {
                eprintln!("no D3D12 debug layer on this PC: texture states are not checked");
                false
            }
        }
    });
    let mut device = None;
    // SAFETY: plain device creation; the out pointer is a live local.
    unsafe {
        if D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device).is_err() {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let software: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            D3D12CreateDevice(&software, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
        }
    }
    device.unwrap()
}

/// What the debug layer holds against the commands so far; `None` without the layer.
fn complaints(device: &ID3D12Device) -> Option<Vec<String>> {
    let messages = device.cast::<ID3D12InfoQueue>().ok()?;
    let mut out = vec![];
    // SAFETY: each message is read into a buffer of the size the layer asked for, aligned for it.
    unsafe {
        for index in 0..messages.GetNumStoredMessages() {
            let mut size = 0;
            let _ = messages.GetMessage(index, None, &mut size);
            let mut buffer = vec![0u64; size.div_ceil(8)];
            let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
            messages
                .GetMessage(index, Some(message), &mut size)
                .unwrap();
            let severity = (*message).Severity;
            if severity == D3D12_MESSAGE_SEVERITY_ERROR
                || severity == D3D12_MESSAGE_SEVERITY_CORRUPTION
            {
                let text = core::slice::from_raw_parts(
                    (*message).pDescription.cast::<u8>(),
                    (*message).DescriptionByteLength,
                );
                out.push(String::from_utf8_lossy(text).into_owned());
            }
        }
        messages.ClearStoredMessages();
    }
    Some(out)
}

fn resource(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain creation on the live device; the out pointer is a live local.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made)
            .unwrap();
    }
    made.unwrap()
}

fn texture(
    device: &ID3D12Device,
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(WIDTH),
        Height: HEIGHT,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: flags,
        ..Default::default()
    };
    let common = D3D12_RESOURCE_STATE_COMMON;
    resource(device, D3D12_HEAP_TYPE_DEFAULT, &desc, common)
}

/// Fills and reads textures on a 3D queue of its own, as Windows and the host would.
struct Outside {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    value: u64,
}
impl Outside {
    fn new(device: &ID3D12Device) -> Self {
        // SAFETY: plain creation on the live device.
        unsafe {
            Self {
                queue: device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        ..Default::default()
                    })
                    .unwrap(),
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                device: device.clone(),
                value: 0,
            }
        }
    }
    fn run(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        self.value += 1;
        // SAFETY: plain recording; a null event makes the call wait until the list ended, so
        // everything recorded lives long enough.
        unsafe {
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let allocator: ID3D12CommandAllocator =
                self.device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, kind, &allocator, None)
                .unwrap();
            record(&list);
            list.Close().unwrap();
            self.queue
                .ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            self.queue.Signal(&self.fence, self.value).unwrap();
            self.fence
                .SetEventOnCompletion(self.value, windows::Win32::Foundation::HANDLE::default())
                .unwrap();
        }
    }
    /// A buffer that holds `texture`, its layout there, and the bytes of a row.
    fn buffer(
        &self,
        texture: &ID3D12Resource,
        heap: D3D12_HEAP_TYPE,
    ) -> (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, usize) {
        let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let (mut row, mut total) = (0u64, 0u64);
        // SAFETY: plain queries into live locals.
        unsafe {
            self.device.GetCopyableFootprints(
                &texture.GetDesc(),
                0,
                1,
                0,
                Some(&mut layout),
                None,
                Some(&mut row),
                Some(&mut total),
            );
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let state = if heap == D3D12_HEAP_TYPE_UPLOAD {
            D3D12_RESOURCE_STATE_GENERIC_READ
        } else {
            D3D12_RESOURCE_STATE_COPY_DEST
        };
        let buffer = resource(&self.device, heap, &desc, state);
        (buffer, layout, row as usize)
    }
    fn places(
        texture: &ID3D12Resource,
        buffer: &ID3D12Resource,
        layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> [D3D12_TEXTURE_COPY_LOCATION; 2] {
        [
            D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(texture.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            },
            D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(buffer.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: layout,
                },
            },
        ]
    }
    /// Fills `texture` with noise that belongs to `seed` and leaves it in the common state. Returns
    /// the bytes of its rows.
    fn fill(&mut self, texture: &ID3D12Resource, seed: u32) -> Vec<u8> {
        let (buffer, layout, row) = self.buffer(texture, D3D12_HEAP_TYPE_UPLOAD);
        let half_floats = layout.Footprint.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
        let mut noise = |at: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // No half float above 2, so none is infinite or not a number.
            let mask = if half_floats && at % 2 == 1 {
                0x3f
            } else {
                0xff
            };
            (state >> 11) as u8 & mask
        };
        let bytes: Vec<u8> = (0..row * HEIGHT as usize).map(&mut noise).collect();
        let pitch = layout.Footprint.RowPitch as usize;
        let mut places = Self::places(texture, &buffer, layout);
        // SAFETY: the buffer has room for `HEIGHT` rows at this pitch; the references the two places
        // hold are released once, after the list ended.
        unsafe {
            let mut data = core::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).unwrap();
            for (y, line) in bytes.chunks_exact(row).enumerate() {
                let to = data.cast::<u8>().add(y * pitch);
                core::ptr::copy_nonoverlapping(line.as_ptr(), to, row);
            }
            buffer.Unmap(0, None);
            let [to, from] = &places;
            self.run(|list| {
                list.CopyTextureRegion(to, 0, 0, 0, from, None);
                back_to_common(list, texture);
            });
            for place in &mut places {
                ManuallyDrop::drop(&mut place.pResource);
            }
        }
        bytes
    }
    /// What `texture`, in the common state, holds.
    fn read(&mut self, texture: &ID3D12Resource) -> Vec<u8> {
        let (buffer, layout, row) = self.buffer(texture, D3D12_HEAP_TYPE_READBACK);
        let pitch = layout.Footprint.RowPitch as usize;
        let mut places = Self::places(texture, &buffer, layout);
        let mut bytes = Vec::with_capacity(row * HEIGHT as usize);
        // SAFETY: as in `fill`; the list ended before the buffer is read.
        unsafe {
            let [from, to] = &places;
            self.run(|list| list.CopyTextureRegion(to, 0, 0, 0, from, None));
            let mut data = core::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).unwrap();
            for y in 0..HEIGHT as usize {
                let line = core::slice::from_raw_parts(data.cast::<u8>().add(y * pitch), row);
                bytes.extend_from_slice(line);
            }
            buffer.Unmap(0, None);
            for place in &mut places {
                ManuallyDrop::drop(&mut place.pResource);
            }
        }
        bytes
    }
}

/// The driver's own retained picture is written, read and written again, the way a dropped picture,
/// a new ring and the next picture do it; the ring textures are read in between, as by the host.
#[test]
fn copied_pictures_are_the_same_and_every_texture_is_common_again() {
    let device = device();
    let mut outside = Outside::new(&device);
    let formats = [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT];
    let kinds = formats.map(|format| [IN_TURNS, RING].map(|flags| (format, flags)));
    for queue in QUEUES {
        for (format, flags) in kinds.into_iter().flatten() {
            let what = format!("{queue:?} {format:?} {flags:?}");
            let mut copier = Copier::new(&device, queue, true).unwrap();
            let render_target = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
            let surface = texture(&device, format, render_target);
            let retained = texture(&device, format, D3D12_RESOURCE_FLAG_NONE);
            let ring = [
                texture(&device, format, flags),
                texture(&device, format, flags),
            ];
            // SAFETY: plain creation on the live device.
            let written: ID3D12Fence =
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
            let _ = complaints(&device);
            for round in 0..3 {
                let first = outside.fill(&surface, 2 * round + 1);
                let pairs = [(&ring[0], &surface), (&retained, &surface)];
                let value = u64::from(round) + 1;
                copier.copy(&pairs, Some((&written, value))).unwrap();
                copier.copy(&[(&ring[1], &retained)], None).unwrap();
                assert!(copier.drain_gpu(&device), "{what}");
                // SAFETY: a plain read of a live fence.
                assert_eq!(unsafe { written.GetCompletedValue() }, value, "{what}");
                assert!(outside.read(&ring[0]) == first, "{what}: ring");
                assert!(
                    outside.read(&ring[1]) == first,
                    "{what}: from the retained one"
                );
                assert!(outside.read(&retained) == first, "{what}: retained");
                let second = outside.fill(&surface, 2 * round + 2);
                assert!(first != second);
                copier.copy(&[(&retained, &surface)], None).unwrap();
                copier.copy(&[(&ring[1], &retained)], None).unwrap();
                assert!(copier.drain_gpu(&device), "{what}");
                assert!(outside.read(&ring[1]) == second, "{what}: written again");
                assert!(outside.read(&ring[0]) == first, "{what}: left alone");
            }
            assert_eq!(complaints(&device).unwrap_or_default(), [""; 0], "{what}");
        }
    }
}

/// Guards the test above: the debug layer does notice a texture that is left in `COPY_DEST`.
#[test]
fn a_texture_left_in_copy_dest_would_be_noticed() {
    let device = device();
    let format = DXGI_FORMAT_B8G8R8A8_UNORM;
    let mut outside = Outside::new(&device);
    let plain = D3D12_RESOURCE_FLAG_NONE;
    let [from, to] = [
        texture(&device, format, plain),
        texture(&device, format, plain),
    ];
    let _ = complaints(&device);
    // SAFETY: textures of one shape, both in the common state, alive until the list ended.
    outside.run(|list| unsafe { list.CopyResource(&to, &from) });
    outside.read(&to);
    if let Some(found) = complaints(&device) {
        assert!(!found.is_empty());
    }
}

/// A queue whose lists are all in flight refuses the next copy without waiting, and one that ends
/// afterwards is drained and timed.
#[test]
fn a_full_queue_refuses_a_copy_and_drains_once_the_card_goes_on() {
    let device = device();
    let format = DXGI_FORMAT_B8G8R8A8_UNORM;
    for queue in QUEUES {
        let mut copier = Copier::new(&device, queue, false).unwrap();
        let from = texture(&device, format, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
        let to = texture(&device, format, RING);
        // SAFETY: plain creation; the wait holds up this test's own queue only.
        let gate: ID3D12Fence = unsafe {
            let gate = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            copier.queue().Wait(&gate, 1).unwrap();
            gate
        };
        for _ in 0..LISTS {
            copier.copy(&[(&to, &from)], None).unwrap();
        }
        assert!(copier.full());
        let refused = copier.copy(&[(&to, &from)], None);
        assert!(matches!(refused, Err(CopyError::Busy)), "{queue:?}");
        assert!(!copier.try_complete_or_removed(&device), "{queue:?}");
        assert_eq!(copier.run(), None, "nothing ended yet");
        // SAFETY: a plain signal of our own fence.
        unsafe { gate.Signal(1).unwrap() };
        assert!(copier.drain_gpu(&device), "{queue:?}");
        assert!(!copier.full());
        assert!(copier.lists.iter().all(|list| list.retained.is_empty()));
        copier.release_completed();
        if copier.clock.is_some() {
            let run = copier.run().expect("the copies were timed");
            assert_eq!((run.queue, run.count), (queue, LISTS as u32));
            // The wait before them is not part of it.
            assert!(run.micros < 1_000_000, "{run:?}");
        } else {
            assert_eq!(queue, CopyQueue::Copy, "a compute queue always has a clock");
        }
        copier.copy(&[(&to, &from)], None).unwrap();
        assert!(copier.drain_gpu(&device), "{queue:?}");
    }
}

#[test]
fn only_a_lasting_write_on_a_compute_queue_needs_a_barrier() {
    let target = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    for (flags, needed) in [
        (D3D12_RESOURCE_FLAG_NONE, true),
        (target, true),
        (RING, false),
        (D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, false),
    ] {
        assert_eq!(needs_barrier(CopyQueue::Compute, flags), needed);
        assert!(!needs_barrier(CopyQueue::Copy, flags));
    }
}

#[test]
fn the_copy_queue_is_only_for_who_asks_for_it() {
    for other in [
        None,
        Some(""),
        Some("compute"),
        Some("1"),
        Some("copyqueue"),
    ] {
        assert_eq!(queue_from_knob(other), CopyQueue::Compute, "{other:?}");
    }
    for copy in ["copy", " Copy "] {
        assert_eq!(queue_from_knob(Some(copy)), CopyQueue::Copy);
    }
}

#[test]
fn only_nvidia_and_the_copy_queue_ask_for_realtime() {
    const NVIDIA: u32 = 0x10de;
    assert!(realtime(CopyQueue::Compute, NVIDIA, true));
    assert!(!realtime(CopyQueue::Compute, VENDOR_AMD, true));
    assert!(realtime(CopyQueue::Copy, VENDOR_AMD, true));
    for queue in QUEUES {
        for vendor in [NVIDIA, VENDOR_AMD, 0x8086] {
            assert!(!realtime(queue, vendor, false));
        }
    }
}

#[test]
fn ticks_become_microseconds_and_a_clock_that_ran_backwards_says_nothing() {
    assert_eq!(ticks_to_micros(1_000, 28_000, 27_000_000), Some(1_000));
    assert_eq!(ticks_to_micros(5, 5, 100_000_000), Some(0));
    assert_eq!(ticks_to_micros(6, 5, 100_000_000), None);
    assert_eq!(ticks_to_micros(0, u64::MAX, 1), Some(u32::MAX));
}
