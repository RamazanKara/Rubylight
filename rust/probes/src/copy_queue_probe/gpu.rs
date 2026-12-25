//! The graphics card side of the copy test.
//!
//! As with a virtual display, one D3D11 device draws the pictures (Windows' desktop) and another
//! device copies them into textures that further devices can open (the host's). The copy runs as
//! the display driver runs it: `CopyResource` on a D3D12 queue with high priority, or on the
//! immediate context of a D3D11 device with the highest priority a normal program can ask for.
//! The driver's own D3D11 way has a realtime priority on top, which a normal program can't get.
use super::{
    hlsl,
    verdict::{Size, Way},
};
use anyhow::{Context, Result, bail};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{GENERIC_ALL, HANDLE, WAIT_OBJECT_0},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Direct3D12::*,
            Dxgi::{Common::*, *},
        },
        System::Threading::{CreateEventW, WaitForSingleObject},
    },
    core::Interface,
};

#[path = "study.rs"]
pub mod study;

/// Buffers a display's swap chain has, and textures the copies go round in.
const BUFFERS: usize = 3;
/// A copy that takes longer has failed.
const STUCK_MS: u32 = 2000;
/// Pictures a second. The issues behind this test were at 120 (issue #370) and 60 (issue #256).
const RATE: u64 = 120;
/// Coloured squares drawn over every picture of a render target of its own.
const SQUARES: i32 = 64;

/// One copy in milliseconds.
pub struct Took {
    /// From handing it in until this program hears that it is done.
    pub wait: f64,
    /// Between the card's own timestamps around it; None where the card has none.
    pub gpu: Option<f64>,
}

/// The `index`th coloured square of picture `frame`: left, top and side, and its colour.
fn square(size: Size, frame: u32, index: i32) -> (i32, i32, i32, [f32; 4]) {
    let (width, height, _) = size.picture();
    let at = |step: i32, room: u32| (index * step + frame as i32 * 7) % (room as i32 - 256);
    let shade = |by: i32| ((index * by + frame as i32) % 97) as f32 / 97.;
    let colour = [shade(13), shade(29), shade(53), 1.];
    (at(397, width), at(211, height), 64 + index * 3, colour)
}

const DESKTOP: &str = r#"
cbuffer Frame : register(b0) { uint frame; uint3 pad; };
float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}
// Smooth areas with fine detail in a quarter of the cells, moving on with every picture.
float4 picture(float4 p : SV_Position) : SV_Target {
    float3 c = float3(p.xy / 4096.0, frac(frame * 0.01));
    uint2 cell = uint2(p.xy) / 8;
    if ((cell.x + cell.y * 3 + frame) % 4 == 0)
        c = frac(sin(dot(p.xy, float2(12.9898, 78.233)) + frame) * 43758.5453);
    return float4(c, 1);
}
"#;

/// A graphics card of this PC.
pub struct Card {
    pub adapter: IDXGIAdapter1,
    pub name: String,
    pub ids: String,
    pub driver: String,
    pub memory: usize,
}

/// The real graphics cards, the one with the most memory of its own first.
pub fn cards() -> Result<Vec<Card>> {
    let mut cards = vec![];
    // SAFETY: plain DXGI enumeration; the description is a live local.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            let desc = adapter.GetDesc1()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let end = desc.Description.iter().position(|&c| c == 0);
            let driver = adapter
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .map_or_else(
                    |_| "unknown".into(),
                    |v| {
                        let part = |shift: u32| (v >> shift) & 0xffff;
                        format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0))
                    },
                );
            cards.push(Card {
                name: String::from_utf16_lossy(
                    &desc.Description[..end.unwrap_or(desc.Description.len())],
                ),
                ids: format!("{:04x}:{:04x}", desc.VendorId, desc.DeviceId),
                driver,
                memory: desc.DedicatedVideoMemory,
                adapter,
            });
        }
    }
    cards.sort_by_key(|card| std::cmp::Reverse(card.memory));
    Ok(cards)
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: every caller passes a handle it just received and owns.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// Waits for a fence on an event, as the host does, without keeping a processor core busy.
struct Waiter(OwnedHandle);
impl Waiter {
    fn new() -> Result<Self> {
        // SAFETY: an unnamed auto-reset event.
        Ok(Self(owned(unsafe {
            CreateEventW(None, false, false, None)?
        })))
    }
    fn wait(
        &self,
        value: u64,
        done: impl Fn() -> u64,
        tell: impl FnOnce(HANDLE) -> windows::core::Result<()>,
    ) -> Result<()> {
        let event = HANDLE(self.0.as_raw_handle());
        tell(event)?;
        // SAFETY: the event lives as long as `self`.
        let signalled = unsafe { WaitForSingleObject(event, STUCK_MS) } == WAIT_OBJECT_0;
        match done() {
            u64::MAX => bail!("the graphics driver was reset during a copy"),
            now if now >= value => Ok(()),
            _ => bail!("a copy did not end within 2 seconds (event {signalled})"),
        }
    }
}

/// A D3D11 device with a fence.
struct Eleven {
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    value: u64,
    waiter: Waiter,
}
impl Eleven {
    /// Copies and says how long that took.
    fn copy(&mut self, from: &ID3D11Texture2D, to: &ID3D11Texture2D) -> Result<Took> {
        let query = |kind| -> Result<ID3D11Query> {
            let mut query = None;
            let desc = D3D11_QUERY_DESC {
                Query: kind,
                MiscFlags: 0,
            };
            // SAFETY: the description and the out pointer are live locals.
            unsafe { self.device.CreateQuery(&desc, Some(&mut query))? };
            query.context("no D3D11 query")
        };
        let clock = query(D3D11_QUERY_TIMESTAMP_DISJOINT)?;
        let (before, after) = (query(D3D11_QUERY_TIMESTAMP)?, query(D3D11_QUERY_TIMESTAMP)?);
        let began = Instant::now();
        // SAFETY: both textures are of this device and have the same size and format, and the
        // queries are its own.
        unsafe {
            self.context.Begin(&clock);
            self.context.End(&before);
            self.context.CopyResource(to, from);
            self.context.End(&after);
            self.context.End(&clock);
        }
        self.finish()?;
        let wait = began.elapsed().as_secs_f64() * 1000.;
        let mut ticks = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let (mut start, mut end) = (0u64, 0u64);
        let read = |query: &ID3D11Query, data: *mut std::ffi::c_void, bytes: usize| {
            // SAFETY: the caller passes a live local of `bytes` bytes, the size of this query.
            unsafe { self.context.GetData(query, Some(data), bytes as u32, 0) }
        };
        let until = Instant::now() + Duration::from_millis(100);
        // The card is done, so the first look normally has them.
        while (ticks.Frequency == 0 || start == 0 || end == 0) && Instant::now() < until {
            read(&clock, (&raw mut ticks).cast(), size_of_val(&ticks))?;
            read(&before, (&raw mut start).cast(), 8)?;
            read(&after, (&raw mut end).cast(), 8)?;
        }
        let sound = ticks.Frequency != 0 && !ticks.Disjoint.as_bool() && start != 0 && end >= start;
        Ok(Took {
            wait,
            gpu: sound.then(|| (end - start) as f64 * 1000. / ticks.Frequency as f64),
        })
    }
    fn new(adapter: &IDXGIAdapter1) -> Result<Self> {
        let (mut device, mut context, mut fence) = (None, None, None);
        // SAFETY: plain device creation on a live adapter; the out pointers are live locals.
        unsafe {
            D3D11CreateDevice(
                &adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device5 = device.context("no D3D11 device")?.cast()?;
            // The display driver asks for the same priority.
            let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);
            device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            Ok(Self {
                context: context.context("no D3D11 context")?.cast()?,
                fence: fence.context("no D3D11 fence")?,
                device,
                value: 0,
                waiter: Waiter::new()?,
            })
        }
    }
    /// Hands in what was recorded and waits until the card has done it.
    fn finish(&mut self) -> Result<()> {
        self.value += 1;
        // SAFETY: plain calls on this device's own objects.
        unsafe {
            self.context.Signal(&self.fence, self.value)?;
            self.context.Flush();
            self.waiter.wait(
                self.value,
                || self.fence.GetCompletedValue(),
                |event| self.fence.SetEventOnCompletion(self.value, event),
            )
        }
    }
}

/// A D3D12 queue as the display driver sets one up.
struct Twelve {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    value: u64,
    waiter: Waiter,
    clock: Option<Clock>,
}
/// Two timestamps of a D3D12 queue, and where they are read.
struct Clock {
    heap: ID3D12QueryHeap,
    read: ID3D12Resource,
    frequency: u64,
}
impl Clock {
    /// None where the card's copy engine has no clock.
    fn new(
        device: &ID3D12Device,
        queue: &ID3D12CommandQueue,
        kind: D3D12_COMMAND_LIST_TYPE,
    ) -> Result<Option<Self>> {
        let copies = kind == D3D12_COMMAND_LIST_TYPE_COPY;
        // SAFETY: plain object creation and queries on live objects; every pointer is to a live
        // local of the size passed with it.
        unsafe {
            let mut can = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
            let asked = device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut can).cast(),
                size_of_val(&can) as u32,
            );
            if copies && (asked.is_err() || !can.CopyQueueTimestampQueriesSupported.as_bool()) {
                return Ok(None);
            }
            let mut heap = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: if copies {
                        D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP
                    } else {
                        D3D12_QUERY_HEAP_TYPE_TIMESTAMP
                    },
                    Count: 2,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            let mut read = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_READBACK,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 16,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut read,
            )?;
            Ok(Some(Self {
                heap: heap.context("no query heap")?,
                read: read.context("no readback buffer")?,
                frequency: queue.GetTimestampFrequency()?,
            }))
        }
    }
    /// The milliseconds between the two, once the card has written them.
    fn read(&self) -> Result<f64> {
        let mut data = std::ptr::null_mut();
        // SAFETY: the buffer has the 16 bytes read here, and the card is done with it.
        let [start, end] = unsafe {
            self.read.Map(0, None, Some(&mut data))?;
            let ticks = data.cast::<[u64; 2]>().read();
            self.read.Unmap(0, None);
            ticks
        };
        Ok(end.saturating_sub(start) as f64 * 1000. / self.frequency as f64)
    }
}
impl Twelve {
    fn new(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> Result<Self> {
        Self::at(device, kind, D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0)
    }
    fn at(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE, priority: i32) -> Result<Self> {
        // SAFETY: plain object creation on a live device; the list is closed at once so that
        // the first copy can reset it.
        unsafe {
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: kind,
                Priority: priority,
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, kind, &allocator, None)?;
            list.Close()?;
            Ok(Self {
                clock: Clock::new(device, &queue, kind)?,
                queue,
                allocator,
                list,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                value: 0,
                waiter: Waiter::new()?,
            })
        }
    }
    /// Runs what `record` puts on the list and waits for it: the milliseconds until then.
    fn run(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Result<f64> {
        self.value += 1;
        let began = Instant::now();
        // SAFETY: the last list on this allocator has ended (each is waited for), and the callers
        // keep what they record alive meanwhile.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            record(&self.list);
            self.list.Close()?;
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast::<ID3D12CommandList>()?)]);
            self.queue.Signal(&self.fence, self.value)?;
            self.waiter.wait(
                self.value,
                || self.fence.GetCompletedValue(),
                |event| self.fence.SetEventOnCompletion(self.value, event),
            )?;
        }
        Ok(began.elapsed().as_secs_f64() * 1000.)
    }
    /// Both textures are in the common state, which a copy promotes, and go back to it by
    /// themselves: the source is only read, and the target allows simultaneous access.
    fn copy(&mut self, from: &ID3D12Resource, to: &ID3D12Resource) -> Result<Took> {
        // SAFETY: plain recording on the open list with live objects of its device.
        self.timed(|list| unsafe { list.CopyResource(to, from) })
    }
    /// Like [`Self::run`], with the card's own time for it.
    fn timed(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Result<Took> {
        let clock = self.clock.take();
        let wait = self.run(|list| {
            // SAFETY: plain recording on the open list with live objects of its device.
            unsafe {
                if let Some(clock) = &clock {
                    list.EndQuery(&clock.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                }
                record(list);
                if let Some(clock) = &clock {
                    list.EndQuery(&clock.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                    let kind = D3D12_QUERY_TYPE_TIMESTAMP;
                    list.ResolveQueryData(&clock.heap, kind, 0, 2, &clock.read, 0);
                }
            }
        })?;
        self.clock = clock;
        let gpu = self.clock.as_ref().map(Clock::read).transpose()?;
        Ok(Took { wait, gpu })
    }
}

/// One buffer of the display and one target, as every device sees them.
struct Pair {
    drawn: Option<ID3D11RenderTargetView>,
    from11: ID3D11Texture2D,
    from12: ID3D12Resource,
    to11: ID3D11Texture2D,
    to12: ID3D12Resource,
    own: Option<Own>,
}
impl Pair {
    /// What a D3D12 queue copies from.
    fn source(&self) -> &ID3D12Resource {
        self.own.as_ref().map_or(&self.from12, |own| &own.from12)
    }
}
/// Render targets the copying devices made and draw to themselves, shared with nobody.
struct Own {
    from11: ID3D11Texture2D,
    view11: ID3D11RenderTargetView,
    from12: ID3D12Resource,
    view12: ID3D12DescriptorHeap,
}

/// The devices and queues of one card.
pub struct Bench {
    desktop: Eleven,
    vertex: Option<ID3D11VertexShader>,
    pixel: Option<ID3D11PixelShader>,
    constants: ID3D11Buffer,
    three_d: Eleven,
    device: ID3D12Device,
    copy: Twelve,
    compute: Twelve,
    direct: Twelve,
    /// Draws the render targets of [`Own`].
    painter: Twelve,
    drawn: u32,
    /// Pictures a second, at most.
    pub rate: u64,
    /// How many the last run drew: a slow copy leaves time for fewer.
    pub pictures: u32,
}
impl Bench {
    pub fn new(card: &Card) -> Result<Self> {
        let desktop = Eleven::new(&card.adapter)?;
        let (mut vertex, mut pixel, mut constants, mut device) = (None, None, None, None);
        // SAFETY: plain object creation on live devices; the out pointers are live locals.
        unsafe {
            let vs = hlsl::compile("desktop", DESKTOP, c"vertex", c"vs_5_0")?;
            let ps = hlsl::compile("desktop", DESKTOP, c"picture", c"ps_5_0")?;
            desktop
                .device
                .CreateVertexShader(&vs, None, Some(&mut vertex))?;
            desktop
                .device
                .CreatePixelShader(&ps, None, Some(&mut pixel))?;
            desktop.device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 16,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            D3D12CreateDevice(&card.adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
        }
        let device: ID3D12Device = device.context("no D3D12 device")?;
        Ok(Self {
            vertex,
            pixel,
            constants: constants.context("no constants")?,
            three_d: Eleven::new(&card.adapter)?,
            copy: Twelve::new(&device, D3D12_COMMAND_LIST_TYPE_COPY)?,
            compute: Twelve::new(&device, D3D12_COMMAND_LIST_TYPE_COMPUTE)?,
            direct: Twelve::new(&device, D3D12_COMMAND_LIST_TYPE_DIRECT)?,
            painter: Twelve::new(&device, D3D12_COMMAND_LIST_TYPE_DIRECT)?,
            desktop,
            device,
            drawn: 0,
            rate: RATE,
            pictures: 0,
        })
    }

    fn texture(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        flags: D3D12_RESOURCE_FLAGS,
    ) -> Result<ID3D12Resource> {
        let mut texture = None;
        // SAFETY: a plain texture on a live device; the out pointer is a live local.
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_SHARED,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(width),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: flags,
                    Alignment: 0,
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut texture,
            )?;
        }
        texture.context("no texture")
    }

    fn pair(&self, size: Size) -> Result<Pair> {
        let (width, height, bytes) = size.picture();
        let format = if bytes == 8 {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };
        let sample = DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        };
        // SAFETY: plain textures on live devices. Each shared handle is owned at once and only
        // borrowed by the devices that open it; the out pointers are live locals.
        unsafe {
            // The display's buffer: a render target of the desktop's device.
            let mut source = None;
            self.desktop.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: sample,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0
                        | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                        as u32,
                    ..Default::default()
                },
                None,
                Some(&mut source),
            )?;
            let source = source.context("no source texture")?;
            let mut drawn = None;
            self.desktop
                .device
                .CreateRenderTargetView(&source, None, Some(&mut drawn))?;
            let handle = owned(source.cast::<IDXGIResource1>()?.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                None,
            )?);
            let mut from12 = None;
            self.device
                .OpenSharedHandle(HANDLE(handle.as_raw_handle()), &mut from12)
                .context("opening the display's picture in D3D12")?;
            let from11 = self
                .three_d
                .device
                .OpenSharedResource1(HANDLE(handle.as_raw_handle()))?;
            // The host's texture: see `Compute::share_texture` for the flags.
            let to12 = self.texture(
                width,
                height,
                format,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                    | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            )?;
            let handle = owned(
                self.device
                    .CreateSharedHandle(&to12, None, GENERIC_ALL.0, None)?,
            );
            let to11 = self
                .three_d
                .device
                .OpenSharedResource1(HANDLE(handle.as_raw_handle()))
                .context("opening the target in D3D11")?;
            Ok(Pair {
                own: (size == Size::FourKHdrOwn)
                    .then(|| self.own(width, height, format))
                    .transpose()?,
                drawn,
                from11,
                from12: from12.context("no source in D3D12")?,
                to11,
                to12,
            })
        }
    }

    fn own(&self, width: u32, height: u32, format: DXGI_FORMAT) -> Result<Own> {
        let sample = DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        };
        // SAFETY: plain textures and views on live devices; the out pointers are live locals.
        unsafe {
            let (mut from11, mut view11) = (None, None);
            self.three_d.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: sample,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut from11),
            )?;
            let from11 = from11.context("no D3D11 render target")?;
            self.three_d
                .device
                .CreateRenderTargetView(&from11, None, Some(&mut view11))?;
            let mut from12: Option<ID3D12Resource> = None;
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(width),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: sample,
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    Alignment: 0,
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut from12,
            )?;
            let from12 = from12.context("no D3D12 render target")?;
            let view12: ID3D12DescriptorHeap =
                self.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                        NumDescriptors: 1,
                        ..Default::default()
                    })?;
            self.device.CreateRenderTargetView(
                &from12,
                None,
                view12.GetCPUDescriptorHandleForHeapStart(),
            );
            Ok(Own {
                from11,
                view11: view11.context("no D3D11 view")?,
                from12,
                view12,
            })
        }
    }

    /// Draws squares into the render target the next copy reads, and leaves it in the common
    /// state, in which a copy queue has to find it.
    fn paint(&mut self, size: Size, own: &Own, way: Option<Way>) -> Result<()> {
        let frame = self.drawn;
        let ground = [0.1, 0.2, 0.3, 1.];
        if way == Some(Way::ThreeD) {
            let context: ID3D11DeviceContext1 = self.three_d.context.cast()?;
            // SAFETY: plain clears of this device's own view; the slices outlive the calls.
            unsafe {
                context.ClearRenderTargetView(&own.view11, &ground);
                for index in 0..SQUARES {
                    let (left, top, side, colour) = square(size, frame, index);
                    let area = windows::Win32::Foundation::RECT {
                        left,
                        top,
                        right: left + side,
                        bottom: top + side,
                    };
                    context.ClearView(&own.view11, &colour, Some(&[area]));
                }
            }
            return self.three_d.finish();
        }
        self.painter.run(|list| {
            let turn = |before, after| {
                let mut barrier = [D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(
                            D3D12_RESOURCE_TRANSITION_BARRIER {
                                pResource: std::mem::ManuallyDrop::new(Some(own.from12.clone())),
                                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                                StateBefore: before,
                                StateAfter: after,
                            },
                        ),
                    },
                }];
                // SAFETY: the list is open, and the one reference the barrier holds is released
                // once, after the call.
                unsafe {
                    list.ResourceBarrier(&barrier);
                    std::mem::ManuallyDrop::drop(&mut (*barrier[0].Anonymous.Transition).pResource);
                }
            };
            turn(
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            );
            // SAFETY: plain clears of a live view on the open list.
            unsafe {
                let view = own.view12.GetCPUDescriptorHandleForHeapStart();
                list.ClearRenderTargetView(view, &ground, None);
                for index in 0..SQUARES {
                    let (left, top, side, colour) = square(size, frame, index);
                    let area = windows::Win32::Foundation::RECT {
                        left,
                        top,
                        right: left + side,
                        bottom: top + side,
                    };
                    list.ClearRenderTargetView(view, &colour, Some(&[area]));
                }
            }
            turn(
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COMMON,
            );
        })?;
        Ok(())
    }

    /// Draws the next picture and waits until it is there: the copy's time starts after that.
    fn draw(&mut self, size: Size, pair: &Pair, way: Option<Way>) -> Result<()> {
        let (width, height, _) = size.picture();
        self.drawn = self.drawn.wrapping_add(1);
        if let Some(own) = &pair.own {
            return self.paint(size, own, way);
        }
        let values = [self.drawn, 0, 0, 0];
        let context = &self.desktop.context;
        // SAFETY: plain drawing with this device's own objects; `values` outlives the call.
        unsafe {
            context.UpdateSubresource(&self.constants, 0, None, values.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            context.VSSetShader(self.vertex.as_ref(), None);
            context.PSSetShader(self.pixel.as_ref(), None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.OMSetRenderTargets(Some(std::slice::from_ref(&pair.drawn)), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            context.Draw(3, 0);
            context.OMSetRenderTargets(None, None);
        }
        self.desktop.finish()
    }

    /// [`Self::rate`] pictures a second of `size` for `time`, copied the given `way` (None: only drawn).
    /// Each copy without those of the first quarter of a second.
    pub fn run(&mut self, size: Size, way: Option<Way>, time: Duration) -> Result<Vec<Took>> {
        let pairs: Vec<Pair> = (0..BUFFERS)
            .map(|_| self.pair(size))
            .collect::<Result<_>>()?;
        let step = Duration::from_nanos(1_000_000_000 / self.rate);
        let start = Instant::now();
        let mut due = start;
        let mut times = vec![];
        self.pictures = 0;
        for pair in pairs.iter().cycle() {
            let now = Instant::now();
            if now - start >= time {
                break;
            }
            // A late picture moves the ones after it, as on a display; none is made up for.
            due = (due + step).max(now);
            std::thread::sleep(due - now);
            self.draw(size, pair, way)?;
            self.pictures += 1;
            let from11 = pair.own.as_ref().map_or(&pair.from11, |own| &own.from11);
            let from12 = pair.source();
            let late = start.elapsed() >= Duration::from_millis(250);
            let took = match way {
                None => continue,
                Some(Way::Copy) => self.copy.copy(from12, &pair.to12)?,
                Some(Way::Compute) => self.compute.copy(from12, &pair.to12)?,
                Some(Way::Direct) => self.direct.copy(from12, &pair.to12)?,
                Some(Way::ThreeD) => self.three_d.copy(from11, &pair.to11)?,
            };
            if late {
                times.push(took);
            }
        }
        Ok(times)
    }

    /// What Windows allows other devices to do with a shared picture of the display while it is
    /// copied: a picture for simultaneous access is not kept compressed.
    pub fn source_flags(&self) -> Result<i32> {
        // SAFETY: plain query of a live texture.
        Ok(unsafe { self.pair(Size::Qhd)?.from12.GetDesc() }.Flags.0)
    }
}
