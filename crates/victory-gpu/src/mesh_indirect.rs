//! Indirect mesh dispatches of pipelines drawn without mesh shaders (issue
//! #3). Each record's group count is on the GPU, so a pass of ours turns
//! the (clamped) records into two command lists for `ExecuteIndirect`:
//!
//! * for the mesh program run as compute: per record, the addresses of its
//!   `u0`-`u2` (root UAVs) in one buffer, then its grid constant and dispatch;
//! * for the draw: per record, the address of its vertex records (`t0`),
//!   then an indexed draw of its triangles (or, for programs with
//!   per-primitive outputs, an unindexed draw of three vertices per
//!   primitive).
//!
//! Records follow each other in the buffer, so `t1` (indices) and `t2`
//! (per-primitive records) stay bound at the start of their regions: a
//! record's draw starts at its first index (`StartIndexLocation`) or its
//! first primitive's first vertex (`StartVertexLocation`, which
//! `SV_VertexID` includes).
//!
//! The pass is HLSL compiled by the system's compiler, like the argument
//! clamp ([`crate::indirect`]).
//!
//! shortcut: the buffer holds [`BYTES`] of output; records past it run
//! empty. Each workgroup loads and writes a batch of records in parallel.
//! Scratch admission is ordered so a record that does not fit cannot evict
//! a later, smaller record.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

/// The output one indirect mesh dispatch may write (vertex, index and
/// per-primitive records of all its records' groups, with their regions'
/// alignment): a power of two, so the list's buffer is no bigger.
pub(crate) const BYTES: u64 = 32 << 20;
pub(crate) fn grid_enabled() -> bool {
    static GRID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GRID.get_or_init(|| std::env::var_os("VICTORY_MESH_GRID_3D").is_some_and(|v| v == "1"))
}

/// VKD3D-Proton maps DXIL VertexID to Vulkan VertexIndex, which includes
/// BaseVertexLocation. The shared vertex SRV relies on that behavior.
pub(crate) fn supports_merge() -> bool {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| unsafe {
        GetModuleHandleA(s!("ntdll.dll")).is_ok_and(|module| {
            GetProcAddress(module, s!("wine_get_version")).is_some()
        })
    })
}

pub(crate) fn batch_mode() -> BatchMode {
    static MODE: std::sync::OnceLock<BatchMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        if std::env::var_os("VICTORY_EI_FLAT").is_some_and(|v| v == "1") {
            BatchMode::Flat
        } else if std::env::var_os("VICTORY_EI_MERGE").is_some_and(|v| v == "1") {
            BatchMode::Merge
        } else {
            BatchMode::Original
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchMode {
    Original,
    Merge,
    Flat,
}

static BATCH_COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

pub(crate) fn note_batch(records: u32, mode: BatchMode) {
    let (calls, slots) = match mode {
        BatchMode::Original => (0, None),
        BatchMode::Merge => (1, Some(3)),
        BatchMode::Flat => (2, Some(4)),
    };
    BATCH_COUNTS[calls].fetch_add(1, Relaxed);
    if let Some(slots) = slots {
        BATCH_COUNTS[slots].fetch_add(u64::from(records), Relaxed);
    }
}

pub(crate) fn take_batches() -> [u64; 5] {
    BATCH_COUNTS.each_ref().map(|count| count.swap(0, Relaxed))
}

pub(crate) fn adjacent_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| batch_mode() != BatchMode::Original
        && std::env::var_os("VICTORY_EI_ADJACENT").is_some_and(|v| v == "1"))
}

macro_rules! adjacent_reasons {
    ($($reason:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        #[repr(usize)]
        pub(crate) enum AdjacentReason { $($reason),+ }

        const ADJACENT_REASONS: &[AdjacentReason] = &[$(AdjacentReason::$reason),+];
    };
}

adjacent_reasons!(
    TestOrSkipped, PipelineUnavailable, NativeOrNonMesh, Expanded, MeshWrites,
    PixelWrites, Grid3d, SignatureUnavailable, DirectSize,
    IndirectCountBuffer, IndirectRecordCount, IndirectStride, IndirectSize,
    ArgumentAlignment, ArgumentBuffer, ArgumentOffset, DifferentBuffer,
    DifferentCallKind, BatchCapacity, PipelineChange, GraphicsTableChange,
    GraphicsViewChange, GraphicsConstantsChange, OtherState, HostCommand,
    WaitOrCut, ConverterOrScratch,
);

static ADJACENT_BLOCKS: [AtomicU64; ADJACENT_REASONS.len()] =
    [const { AtomicU64::new(0) }; ADJACENT_REASONS.len()];

pub(crate) fn adjacent_block(reason: AdjacentReason) {
    ADJACENT_BLOCKS[reason as usize].fetch_add(1, Relaxed);
}

pub(crate) fn report_adjacent_blocks(frames: f64) {
    if !adjacent_enabled() {
        return;
    }
    for &reason in ADJACENT_REASONS {
        let count = ADJACENT_BLOCKS[reason as usize].swap(0, Relaxed);
        if count != 0 {
            tracing::info!(?reason, count, frames, "adjacent mesh batch blocked");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdjacentPolicy {
    Parallel,
    Ordered,
}

static ADJACENT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

pub(crate) fn note_adjacent(calls: u32, ordered: bool, table_change: bool) {
    ADJACENT[0].fetch_add(1, Relaxed);
    ADJACENT[1].fetch_add(u64::from(calls), Relaxed);
    if ordered {
        ADJACENT[2].fetch_add(1, Relaxed);
        ADJACENT[3].fetch_add(u64::from(calls), Relaxed);
    }
    if table_change {
        ADJACENT[4].fetch_add(1, Relaxed);
    }
}

pub(crate) fn take_adjacent() -> [u64; 5] {
    ADJACENT.each_ref().map(|count| count.swap(0, Relaxed))
}

pub(crate) const FLAT_MAX_RECORDS: u32 = 64;
pub(crate) const FLAT_TABLE_OFFSET: u32 = 256;
pub(crate) const FLAT_TABLE_BYTES: u32 = FLAT_MAX_RECORDS * 8;

pub(crate) fn group_count(grid: [u32; 3]) -> Option<u32> {
    if grid.iter().any(|&axis| axis > 65_535) {
        return None;
    }
    let [x, y, z] = grid;
    let total = u64::from(x) * u64::from(y) * u64::from(z);
    (total <= 1 << 22).then_some(total as u32)
}

#[test]
fn mesh_grid_checks_axes_and_product() {
    assert_eq!(group_count([2, 3, 4]), Some(24));
    assert_eq!(group_count([65_535, 1, 0]), Some(0));
    assert_eq!(group_count([256, 256, 64]), Some(1 << 22));
    assert_eq!(group_count([256, 256, 65]), None);
    assert_eq!(group_count([65_536, 1, 1]), None);
    assert_eq!(group_count([u32::MAX; 3]), None);
}

/// Bytes per compute command: three root UAV addresses, packed grid
/// dimensions as one root constant, and a dispatch.
pub(crate) const COMPUTE_STRIDE: u32 = 40;
/// Bytes per draw command: a root SRV address and an indexed draw (padded)
/// or an unindexed one.
pub(crate) const fn draw_stride(expanded: bool) -> u32 {
    if expanded { 24 } else { 32 }
}

const SOURCE: &str = r#"
cbuffer Plan : register(b0) {
    uint records; uint stride; uint counted; uint capacity;
    uint vertex_bytes; uint primitives; uint prim_bytes; uint expanded;
    uint2 vertices; uint2 indices; uint2 prims; uint draws; uint mode;
};
// The title's dispatch grids and their optional record count.
ByteAddressBuffer args : register(t0);
ByteAddressBuffer count : register(t1);
RWStructuredBuffer<uint> commands : register(u0);
uint2 at(uint2 base, uint offset) {
    uint lo = base.x + offset;
    return uint2(lo, base.y + (lo < base.x ? 1u : 0u));
}
uint groups(uint3 grid) {
    if (any(grid == 0u) || any(grid > 65535u)) return 0;
    uint xy = grid.x * grid.y;
    return xy <= (1u << 22) / grid.z ? xy * grid.z : 0;
}
uint3 load_grid(uint i) {
    if ((mode & 8u) != 0) {
        uint offset = count.Load(i * 4u);
        uint x = args.Load(offset);
        // Each standalone indirect call had this many scratch slots.
        return uint3(x <= stride ? x : 0u, 1u, 1u);
    }
    if ((mode & 1u) != 0) return args.Load3(i * stride);
    return uint3(args.Load(i * stride), 1, 1);
}
void emit_record(uint i, uint3 grid, uint used, uint g) {
    if (g == 0) grid = uint3(0, 1, 1);
    uint c = i * 10;
    uint2 vertex = at(vertices, used * vertex_bytes);
    uint2 index = at(indices, used * primitives * 12);
    uint2 prim = at(prims, used * prim_bytes);
    commands[c] = vertex.x;
    commands[c + 1] = vertex.y;
    commands[c + 2] = index.x;
    commands[c + 3] = index.y;
    commands[c + 4] = prim.x;
    commands[c + 5] = prim.y;
    if ((mode & 1u) != 0) {
        commands[c + 6] = grid.x | (grid.y << 16);
        commands[c + 7] = grid.x;
        commands[c + 8] = grid.y;
        commands[c + 9] = grid.z;
    } else {
        commands[c + 6] = grid.x;
        commands[c + 7] = 1;
        commands[c + 8] = 1;
        commands[c + 9] = 0;
    }
    uint first = used * primitives * 3;
    uint d = draws / 4 + i * (expanded != 0 ? 6 : 8);
    if ((mode & 2u) != 0) {
        commands[d] = primitives * 3 * g;
        commands[d + 1] = 1u;
        commands[d + 2] = first;
        commands[d + 3] = used * (mode >> 8);
        commands[d + 4] = 0u;
        return;
    }
    commands[d] = vertex.x;
    commands[d + 1] = vertex.y;
    commands[d + 2] = primitives * 3 * g;
    commands[d + 3] = 1;
    commands[d + 4] = first;
    commands[d + 5] = 0;
    if (expanded == 0) {
        commands[d + 6] = 0;
        commands[d + 7] = 0;
    }
}

// One group shares the next free output slot. A rejected record leaves
// that slot unchanged, matching the serial converter's packing.
groupshared uint sizes[64];
groupshared uint starts[64];
[numthreads(64, 1, 1)]
void main(uint lane : SV_GroupIndex) {
    uint n = counted != 0 ? min(count.Load(0), records) : records;
#if FLAT_CONVERTER
    {
        uint active_groups = 0u;
        if (lane < n) active_groups = groups(load_grid(lane));
        sizes[lane] = active_groups;
        GroupMemoryBarrierWithGroupSync();
        if (lane == 0) {
            uint used = 0u;
            for (uint i = 0u; i < records; i++) {
                starts[i] = used;
                uint g = sizes[i];
                if (g <= min(capacity, 65535u) - used) used += g;
                sizes[i] = used;
            }
            commands[0] = used;
            commands[1] = 1u;
            commands[2] = 1u;
            uint d = draws / 4u;
            commands[d] = used * primitives * 3u;
            commands[d + 1u] = 1u;
            commands[d + 2u] = 0u;
            commands[d + 3u] = 0u;
            commands[d + 4u] = 0u;
        }
        GroupMemoryBarrierWithGroupSync();
        uint row = (draws + 256u) / 4u;
        commands[row + lane] = lane < records ? sizes[lane] : 0xffffffffu;
        commands[row + 64u + lane] = lane < records ? starts[lane] : 0u;
    }
#else
    if (records == 1) {
        if (lane == 0) {
            uint3 grid = n != 0 ? load_grid(0) : uint3(0, 0, 0);
            uint g = groups(grid);
            emit_record(0, grid, 0, g <= capacity ? g : 0);
        }
        return;
    }

    uint used = 0;
    for (uint first = 0; first < records; first += 64) {
        uint i = first + lane;
        uint3 grid = i < n ? load_grid(i) : uint3(0, 0, 0);
        sizes[lane] = groups(grid);
        GroupMemoryBarrierWithGroupSync();
        if (lane == 0) {
            uint end = min(64u, records - first);
            for (uint j = 0; j < end; j++) {
                // Ordered draws consume each dispatch before the next one
                // writes, so their records can reuse the same output region.
                if ((mode & 16u) != 0) used = 0;
                uint g = sizes[j];
                starts[j] = used;
                if (g <= capacity - used) {
                    used += g;
                } else {
                    sizes[j] = 0;
                }
            }
        }
        GroupMemoryBarrierWithGroupSync();
        if (i < records) emit_record(i, grid, starts[lane], sizes[lane]);
        GroupMemoryBarrierWithGroupSync();
    }
#endif
}
"#;

pub(crate) struct Convert {
    pub(crate) root: ID3D12RootSignature,
    pub(crate) pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Convert {}
// SAFETY: as above.
unsafe impl Sync for Convert {}

/// The conversion pass on the host device, made once.
pub(crate) fn convert() -> Option<&'static Convert> {
    static CONVERT: std::sync::OnceLock<Option<Convert>> = std::sync::OnceLock::new();
    CONVERT
        .get_or_init(|| {
            let device = &crate::host::host()?.device;
            match make(device) {
                Ok(c) => Some(c),
                Err(e) => {
                    tracing::warn!(error = %e, "no mesh fallback argument pass: indirect mesh dispatches dropped");
                    None
                }
            }
        })
        .as_ref()
}

pub(crate) fn convert_flat() -> Option<&'static Convert> {
    static CONVERT: std::sync::OnceLock<Option<Convert>> = std::sync::OnceLock::new();
    CONVERT.get_or_init(|| {
        let device = &crate::host::host()?.device;
        match make_variant(device, true) {
            Ok(converter) => Some(converter),
            Err(error) => {
                tracing::warn!(%error, "flat mesh argument converter refused");
                None
            }
        }
    }).as_ref()
}

pub(crate) fn check_helper() -> windows::core::Result<()> {
    let device = &crate::host::host().ok_or_else(windows::core::Error::empty)?.device;
    make(device)?;
    if batch_mode() == BatchMode::Flat {
        make_variant(device, true)?;
    }
    Ok(())
}

// Serialize the signature separately. Wine's compiler handles this shader
// using the same SRV reads and structured UAV writes as the argument clamp.
fn converter_root(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    let constants = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                Num32BitValues: 16,
                ..Default::default()
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let descriptor = |kind, register| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: register,
                RegisterSpace: 0,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    crate::host::helper_root_signature(
        device,
        &[
            constants,
            descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
        &[],
    )
}

fn compile(flat: bool) -> windows::core::Result<ID3DBlob> {
    let source = format!("#define FLAT_CONVERTER {}\n{SOURCE}", u8::from(flat));
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("mesh_indirect"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            let message = String::from_utf8_lossy(text);
            tracing::warn!("mesh fallback argument pass: {message}");
            return Err(windows::core::Error::new(e.code(), message.as_ref()));
        }
        return Err(e);
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn make(device: &ID3D12Device) -> windows::core::Result<Convert> {
    make_variant(device, false)
}

fn make_variant(device: &ID3D12Device, flat: bool) -> windows::core::Result<Convert> {
    let code = compile(flat)?;
    let root = converter_root(device)?;
    // SAFETY: the blob owns its bytes and the description borrows the live root.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let pso: ID3D12PipelineState =
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: bytes.as_ptr().cast(),
                    BytecodeLength: bytes.len(),
                },
                ..Default::default()
            })?;
        Ok(Convert { root, pso })
    }
}

/// The command signatures a fallback pipeline's indirect mesh dispatches
/// execute, under its root signature `root` (`outputs`: the root
/// parameters of `u0`-`u2`; `vertices`: of `t0`).
pub(crate) struct Signatures {
    pub(crate) compute: ID3D12CommandSignature,
    pub(crate) draw: ID3D12CommandSignature,
}

pub(crate) fn signatures(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    outputs: [u32; 3],
    grid: Option<(u32, u32)>,
    vertices: u32,
    expanded: bool,
) -> windows::core::Result<Signatures> {
    let uav = |index| D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_UNORDERED_ACCESS_VIEW,
        Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
            UnorderedAccessView: D3D12_INDIRECT_ARGUMENT_DESC_0_4 {
                RootParameterIndex: index,
            },
        },
    };
    let plain = |kind| D3D12_INDIRECT_ARGUMENT_DESC {
        Type: kind,
        ..Default::default()
    };
    let mut compute = vec![uav(outputs[0]), uav(outputs[1]), uav(outputs[2])];
    if let Some((parameter, offset)) = grid {
        compute.push(D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                    RootParameterIndex: parameter,
                    DestOffsetIn32BitValues: offset,
                    Num32BitValuesToSet: 1,
                },
            },
        });
    }
    compute.push(plain(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH));
    let draw = [
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_SHADER_RESOURCE_VIEW,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                ShaderResourceView: D3D12_INDIRECT_ARGUMENT_DESC_0_3 {
                    RootParameterIndex: vertices,
                },
            },
        },
        plain(if expanded {
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW
        } else {
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED
        }),
    ];
    let make = |args: &[D3D12_INDIRECT_ARGUMENT_DESC],
                stride|
     -> windows::core::Result<ID3D12CommandSignature> {
        let desc = D3D12_COMMAND_SIGNATURE_DESC {
            ByteStride: stride,
            NumArgumentDescs: args.len() as u32,
            pArgumentDescs: args.as_ptr(),
            NodeMask: 0,
        };
        let mut signature: Option<ID3D12CommandSignature> = None;
        // SAFETY: the description points at live arguments.
        unsafe { device.CreateCommandSignature(&desc, root, &mut signature)? };
        signature.ok_or_else(windows::core::Error::empty)
    };
    Ok(Signatures {
        compute: make(&compute, COMPUTE_STRIDE)?,
        draw: make(&draw, draw_stride(expanded))?,
    })
}

/// Where an indirect mesh dispatch's output goes in its buffer, and how
/// many groups fit: vertex records at 0, indices at `indices`, per-primitive
/// records at `prims`; `bytes` in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Regions {
    pub(crate) capacity: u32,
    pub(crate) indices: u64,
    pub(crate) prims: u64,
    pub(crate) index_bytes: u64,
    pub(crate) bytes: u64,
}

pub(crate) fn regions(layout: &victory_shader::emit::MeshLayout) -> Regions {
    let per_group: u64 = layout.bytes(1).iter().sum();
    // Alignment adds at most 2 * 255 bytes, the end 16.
    let room = BYTES - 1024;
    let capacity = (room / per_group.max(1)).clamp(1, u64::from(u32::MAX)) as u32;
    regions_for(layout, capacity)
}

pub(crate) fn regions_for(layout: &victory_shader::emit::MeshLayout, capacity: u32) -> Regions {
    let [v, i, p] = layout.bytes(capacity);
    let aligned = |n: u64| n.next_multiple_of(256);
    Regions {
        capacity,
        indices: aligned(v),
        prims: aligned(v) + aligned(i),
        index_bytes: i,
        // At least a little past `u2`'s start (see `draw`).
        bytes: aligned(v) + aligned(i) + p.max(16),
    }
}

/// The pass's root constants (see `SOURCE`'s `Plan`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    (records, stride, counted): (u32, u32, bool),
    layout: &victory_shader::emit::MeshLayout,
    regions: &Regions,
    expanded: bool,
    data: u64,
    draws: u32,
    mesh_grid: bool,
) -> [u32; 16] {
    let split = |a: u64| [a as u32, (a >> 32) as u32];
    let [v, _, p] = layout.bytes(1);
    let [vl, vh] = split(data);
    let [il, ih] = split(data + regions.indices);
    let [pl, ph] = split(data + regions.prims);
    [
        records,
        stride,
        u32::from(counted),
        regions.capacity,
        v as u32,
        layout.max_primitives,
        p as u32,
        u32::from(expanded),
        vl,
        vh,
        il,
        ih,
        pl,
        ph,
        draws,
        u32::from(mesh_grid),
    ]
}

/// Records the pass: `records` title records `stride` bytes apart at
/// `args` (and their count at `count`, if the title gives one), both in
/// NON_PIXEL_SHADER_RESOURCE; the commands go to `commands`, in UNORDERED_ACCESS. Replaces the list's compute root signature and pipeline.
pub(crate) fn record(
    list: &ID3D12GraphicsCommandList,
    c: &Convert,
    plan: &[u32; 16],
    args: u64,
    count: Option<u64>,
    commands: u64,
) {
    // SAFETY: an open list; our root signature and pipeline, and buffers
    // the caller's list keeps alive.
    unsafe {
        list.SetComputeRootSignature(&c.root);
        list.SetPipelineState(&c.pso);
        list.SetComputeRoot32BitConstants(0, 16, plan.as_ptr().cast(), 0);
        list.SetComputeRootShaderResourceView(1, args);
        list.SetComputeRootShaderResourceView(2, count.unwrap_or(args));
        list.SetComputeRootUnorderedAccessView(3, commands);
        list.Dispatch(1, 1, 1);
    }
}

#[cfg(test)]
mod tests;

#[test]
fn argument_converter_compiles_without_a_gpu() {
    compile(false).expect("the host HLSL compiler accepts the mesh argument converter");
}
