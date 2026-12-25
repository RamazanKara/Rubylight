//! `--study`: what a copy on the compute queue costs in other ways, and what the texture it goes to
//! costs the host's colour conversion, which reads it on a compute queue next.
use super::*;
use std::mem::ManuallyDrop;

/// How a picture gets into the host's texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// As the display driver does it: `CopyResource` at high priority into a render target that
    /// allows simultaneous access.
    Driver,
    NormalPriority,
    /// Global realtime priority, which Windows gives to few programs.
    Realtime,
    /// Into a texture without simultaneous access, which the graphics driver may keep compressed.
    /// Needs a barrier.
    OneAtATime,
    /// The same at normal priority. Only in `--cost`.
    OneAtATimeNormal,
    /// `CopyResource` into a texture a compute shader may write.
    Writable,
    /// A compute shader into the same texture, 8x8 pixels a group.
    Shader,
}
impl Variant {
    pub const ALL: [Self; 6] = [
        Self::Driver,
        Self::NormalPriority,
        Self::Realtime,
        Self::OneAtATime,
        Self::Writable,
        Self::Shader,
    ];
    fn flags(self) -> D3D12_RESOURCE_FLAGS {
        let target = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        match self {
            Self::OneAtATime | Self::OneAtATimeNormal => target,
            Self::Writable | Self::Shader => {
                target
                    | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS
                    | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            }
            _ => target | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
        }
    }
}

/// One copy, and the conversion-like pass that reads the picture after it, in milliseconds.
pub struct Figures {
    /// From handing the copy in until this program hears that it is done.
    pub wait: Vec<f64>,
    pub copy: Vec<f64>,
    pub read: Vec<f64>,
}

const SHADERS: &str = r#"
Texture2D<float4> from : register(t0);
RWTexture2D<unorm float4> to8 : register(u0);
RWTexture2D<float4> to16 : register(u0);
RWTexture2D<float> luma : register(u0);
[numthreads(8, 8, 1)] void copy8(uint3 at : SV_DispatchThreadID) { to8[at.xy] = from[at.xy]; }
[numthreads(8, 8, 1)] void copy16(uint3 at : SV_DispatchThreadID) { to16[at.xy] = from[at.xy]; }
[numthreads(8, 8, 1)] void convert(uint3 at : SV_DispatchThreadID) {
    luma[at.xy] = dot(from[at.xy].rgb, float3(0.2126, 0.7152, 0.0722));
}
"#;

fn barrier(
    list: &ID3D12GraphicsCommandList,
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    let mut barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    // SAFETY: the callers' list is open, and the one reference the barrier holds is released once,
    // after the call.
    unsafe {
        list.ResourceBarrier(std::slice::from_ref(&barrier));
        ManuallyDrop::drop(&mut (*barrier.Anonymous.Transition).pResource);
    }
}

pub struct Study {
    root: ID3D12RootSignature,
    copy8: ID3D12PipelineState,
    copy16: ID3D12PipelineState,
    convert: ID3D12PipelineState,
}
impl Study {
    pub fn new(bench: &Bench) -> Result<Self> {
        let ranges = [
            D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        ]
        .map(|kind| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
            ..Default::default()
        });
        let table = D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 2,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        // SAFETY: plain object creation; the descriptions and what they point to are live locals.
        unsafe {
            let mut blob = None;
            D3D12SerializeRootSignature(
                &D3D12_ROOT_SIGNATURE_DESC {
                    NumParameters: 1,
                    pParameters: &table,
                    ..Default::default()
                },
                D3D_ROOT_SIGNATURE_VERSION_1,
                &mut blob,
                None,
            )?;
            let blob = blob.context("no root signature")?;
            let bytes =
                std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
            let root: ID3D12RootSignature = bench.device.CreateRootSignature(0, bytes)?;
            let pipeline = |entry| -> Result<ID3D12PipelineState> {
                let code = hlsl::compile("study", SHADERS, entry, c"cs_5_0")?;
                let mut description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: ManuallyDrop::new(Some(root.clone())),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                };
                let made = bench.device.CreateComputePipelineState(&description);
                ManuallyDrop::drop(&mut description.pRootSignature);
                Ok(made?)
            };
            Ok(Self {
                copy8: pipeline(c"copy8")?,
                copy16: pipeline(c"copy16")?,
                convert: pipeline(c"convert")?,
                root,
            })
        }
    }

    /// Descriptors of a source and a target.
    fn views(
        bench: &Bench,
        from: &ID3D12Resource,
        to: &ID3D12Resource,
    ) -> Result<ID3D12DescriptorHeap> {
        // SAFETY: plain views of live textures in a heap with room for both.
        unsafe {
            let heap: ID3D12DescriptorHeap =
                bench
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 2,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        ..Default::default()
                    })?;
            let mut at = heap.GetCPUDescriptorHandleForHeapStart();
            bench.device.CreateShaderResourceView(from, None, at);
            at.ptr += bench
                .device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            bench
                .device
                .CreateUnorderedAccessView(to, None::<&ID3D12Resource>, None, at);
            Ok(heap)
        }
    }

    fn dispatch(
        &self,
        list: &ID3D12GraphicsCommandList,
        pipeline: &ID3D12PipelineState,
        views: &ID3D12DescriptorHeap,
        size: Size,
    ) {
        let (width, height, _) = size.picture();
        // SAFETY: plain recording on the open list with live objects of its device.
        unsafe {
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(pipeline);
            list.SetComputeRootDescriptorTable(0, views.GetGPUDescriptorHandleForHeapStart());
            list.Dispatch(width.div_ceil(8), height.div_ceil(8), 1);
        }
    }

    /// [`Bench::rate`] pictures a second of `size` for `time`, read after the copy only with
    /// `convert`. None where the card or Windows refuses the variant.
    pub fn run(
        &self,
        bench: &mut Bench,
        size: Size,
        variant: Variant,
        convert: bool,
        time: Duration,
    ) -> Result<Option<Figures>> {
        let compute = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        let high = D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0;
        let priority = match variant {
            Variant::NormalPriority | Variant::OneAtATimeNormal => {
                D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0
            }
            Variant::Realtime => D3D12_COMMAND_QUEUE_PRIORITY_GLOBAL_REALTIME.0,
            _ => high,
        };
        let Ok(mut copier) = Twelve::at(&bench.device, compute, priority) else {
            return Ok(None);
        };
        let mut reader = Twelve::at(&bench.device, compute, high)?;
        let (width, height, _) = size.picture();
        let luma = bench.texture(
            width,
            height,
            DXGI_FORMAT_R16_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        )?;
        struct Turn {
            pair: Pair,
            to: ID3D12Resource,
            copy: Option<ID3D12DescriptorHeap>,
            read: ID3D12DescriptorHeap,
        }
        let mut turns = vec![];
        for _ in 0..BUFFERS {
            let pair = bench.pair(size)?;
            // SAFETY: plain query of a live texture.
            let format = unsafe { pair.from12.GetDesc() }.Format;
            let to = bench.texture(width, height, format, variant.flags())?;
            turns.push(Turn {
                copy: (variant == Variant::Shader)
                    .then(|| Self::views(bench, pair.source(), &to))
                    .transpose()?,
                read: Self::views(bench, &to, &luma)?,
                pair,
                to,
            });
        }
        let common = D3D12_RESOURCE_STATE_COMMON;
        let mut out = Figures {
            wait: vec![],
            copy: vec![],
            read: vec![],
        };
        bench.pictures = 0;
        let start = Instant::now();
        let mut due = start;
        for turn in turns.iter().cycle() {
            let now = Instant::now();
            if now - start >= time {
                break;
            }
            due = (due + Duration::from_nanos(1_000_000_000 / bench.rate)).max(now);
            std::thread::sleep(due - now);
            bench.draw(size, &turn.pair, Some(Way::Compute))?;
            bench.pictures += 1;
            let late = start.elapsed() >= Duration::from_millis(250);
            let from = turn.pair.source();
            let copy = copier.timed(|list| match &turn.copy {
                Some(views) => {
                    let pipeline = if size.picture().2 == 8 {
                        &self.copy16
                    } else {
                        &self.copy8
                    };
                    // The target allows simultaneous access: promoted here, common again after.
                    self.dispatch(list, pipeline, views, size);
                }
                None => {
                    // SAFETY: textures of the same size and format, both in the common state.
                    unsafe { list.CopyResource(&turn.to, from) };
                    if !variant
                        .flags()
                        .contains(D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS)
                    {
                        barrier(list, &turn.to, D3D12_RESOURCE_STATE_COPY_DEST, common);
                    }
                }
            })?;
            let read = if convert {
                let took = reader.timed(|list| {
                    barrier(list, &luma, common, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                    self.dispatch(list, &self.convert, &turn.read, size);
                    barrier(list, &luma, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, common);
                })?;
                took.gpu
            } else {
                None
            };
            if late {
                out.wait.push(copy.wait);
                out.copy.extend(copy.gpu);
                out.read.extend(read);
            }
        }
        Ok(Some(out))
    }
}
