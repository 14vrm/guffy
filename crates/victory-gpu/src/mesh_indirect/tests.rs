//! The argument pass on a device of its own (hardware or WARP). Read back
//! converted commands and the indices written by the mesh compute shader.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::*;

fn device() -> Option<ID3D12Device> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a plain device creation with a valid out pointer. The
    // converter only uses compute and root descriptors.
    let result = unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device) };
    if let Err(error) = result {
        assert!(
            std::env::var_os("VICTORY_REQUIRE_MESH_TEST_DEVICE").is_none(),
            "creating the mesh converter test device: {error}"
        );
        eprintln!("no D3D12 device; skipped: {error}");
    }
    device
}

fn buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    size: u64,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let mut r: Option<ID3D12Resource> = None;
    // SAFETY: a plain buffer creation.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: heap,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: size,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_UNKNOWN,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                },
                state,
                None,
                &mut r,
            )
            .unwrap();
    }
    r.unwrap()
}

fn transition(
    r: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer; the barrier never releases it.
                pResource: unsafe { std::mem::transmute_copy(r) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// Runs the pass over `args` (dwords) with `count` and returns the
/// command dwords it wrote.
fn run(
    device: &ID3D12Device,
    args: &[u32],
    _records: (u32, u32),
    count: Option<u32>,
    plan: impl Fn(u64) -> [u32; 16],
    out_dwords: usize,
) -> Vec<u32> {
    let c = make(device).expect("the pass compiles and the device takes it");
    run_with(device, args, count, out_dwords, |list, args, count, out| {
        // SAFETY: the test retains the output until the queue completes.
        let commands = unsafe { out.GetGPUVirtualAddress() };
        record(list, &c, &plan(commands), args, count, commands);
    })
}

fn run_with(
    device: &ID3D12Device,
    args: &[u32],
    count: Option<u32>,
    out_dwords: usize,
    write: impl FnOnce(&ID3D12GraphicsCommandList, u64, Option<u64>, &ID3D12Resource),
) -> Vec<u32> {
    let mut input = args.to_vec();
    let count_at = input.len() * 4;
    input.push(count.unwrap_or(0));
    let in_bytes = (input.len() * 4) as u64;
    let out_bytes = (out_dwords * 4) as u64;
    let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let upload = buffer(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        in_bytes,
        D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let data = buffer(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        in_bytes,
        uav,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let out = buffer(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        out_bytes,
        uav,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    );
    let readback = buffer(
        device,
        D3D12_HEAP_TYPE_READBACK,
        out_bytes,
        D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    // SAFETY: D3D12 calls on live objects; the fence wait ends the GPU's
    // use of them before they drop.
    unsafe {
        let mut p = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut p)).unwrap();
        std::ptr::copy_nonoverlapping(input.as_ptr(), p.cast::<u32>(), input.len());
        upload.Unmap(0, None);
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .unwrap();
        let alloc: ID3D12CommandAllocator = device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .unwrap();
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
            .unwrap();
        list.CopyBufferRegion(&data, 0, &upload, 0, in_bytes);
        list.ResourceBarrier(&[transition(
            &data,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )]);
        let base = data.GetGPUVirtualAddress();
        write(&list, base, count.map(|_| base + count_at as u64), &out);
        list.ResourceBarrier(&[transition(
            &out,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyResource(&readback, &out);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        while fence.GetCompletedValue() < 1 {
            device.GetDeviceRemovedReason().unwrap();
            std::thread::yield_now();
        }
        let mut p = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut p)).unwrap();
        let v = std::slice::from_raw_parts(p.cast::<u32>(), out_dwords).to_vec();
        readback.Unmap(0, None);
        v
    }
}

#[test]
fn converted_3d_grids_execute_the_translated_mesh_compute_shader() {
    execute_mesh_compute(false);
}

#[test]
fn flat_compute_keeps_guest_groups_local_and_scratch_indices_global() {
    execute_mesh_compute(true);
}

fn execute_mesh_compute(flat: bool) {
    use victory_shader::emit::{
        MESH_COMPUTE_SPACE_BASE, MESH_OUT_SPACE, USER_DATA_SPACE, USER_MESH_GRID,
    };
    use victory_shader::native::{MeshIo, StageIo};
    use victory_shader::{
        Container, HwStage, NativeProgram, RootType, dxbc, emit, io, ir, resource, structure,
    };

    let Some(device) = device() else { return };
    let native = NativeProgram {
        stage: HwStage::Ms,
        wave64: false,
        vgprs: 16,
        layout: vec![],
        used: vec![],
        io: StageIo::Ms(MeshIo {
            outputs: vec![],
            clip_cntl: 0,
            threads: 32,
            max_vertices: 3,
            max_primitives: 1,
            topology: 2,
            lds_bytes: 0,
        }),
        code: [
            0x7E04_0505u32, // v_readfirstlane_b32 s2, v5 (guest group X * 32)
            0x9002_8502, // s_lshr_b32 s2, s2, 5
            0x7E12_02FF,
            0x0020_0400, // v_mov_b32 v9, packed [0, 1, 2]
            0x4A12_1202, // v_add_nc_u32 v9, s2, v9
            0xF800_0941,
            9,           // exp prim, v9
            0xBF81_0000, // s_endpgm
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect(),
    };
    let container = dxbc::build(&[]);
    let container = Container::parse(&container).unwrap();
    let program = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let structured = structure::structure(&program).unwrap();
    let io = io::raise(&program, &native).unwrap();
    let resources =
        resource::track(&program, &native.layout, native.stage, Some(&structured)).unwrap();
    let fallback = if flat {
        emit::emit_mesh_compute_flat(&container, &native, &program, &structured, &io, &resources)
    } else {
        emit::emit_mesh_compute_grid(&container, &native, &program, &structured, &io, &resources, true)
    }.unwrap();
    let shader = &fallback.compute;
    let grid = shader.user_data.iter()
        .find(|word| word.root == RootType::Other(USER_MESH_GRID))
        .map(|word| word.index);
    let constants = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: 0,
                RegisterSpace: MESH_COMPUTE_SPACE_BASE + USER_DATA_SPACE,
                Num32BitValues: shader.user_data_dwords().max(1),
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let descriptor = |kind, register| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: register,
                RegisterSpace: MESH_OUT_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let root = crate::host::helper_root_signature(
        &device,
        &[
            constants,
            descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, emit::MESH_FLAT_TABLE),
        ],
        &[],
    )
    .unwrap();
    // SAFETY: the descriptor borrows the live root and the shader bytes.
    let pso: ID3D12PipelineState = unsafe {
        device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shader.dxil.as_ptr().cast(),
                    BytecodeLength: shader.dxil.len(),
                },
                ..Default::default()
            })
            .unwrap()
    };
    let converter = make_variant(&device, flat).unwrap();
    let signatures = signatures(&device, &root, [1, 2, 3], grid.map(|index| (0, index)), 4, false).unwrap();
    let mut dispatch: Option<ID3D12CommandSignature> = None;
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default()
    };
    unsafe { device.CreateCommandSignature(&D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0,
    }, None::<&ID3D12RootSignature>, &mut dispatch).unwrap() };
    let records = if flat { 3 } else { 2 };
    let draws = (records * COMPUTE_STRIDE).next_multiple_of(256);
    let command_bytes = draws + if flat {
        FLAT_TABLE_OFFSET + FLAT_TABLE_BYTES
    } else {
        records * draw_stride(false)
    };
    let commands = buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        u64::from(command_bytes),
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    );
    let regions = Regions {
        capacity: 16,
        indices: 256,
        prims: 512,
        index_bytes: 16 * 12,
        bytes: 528,
    };
    let words = run_with(
        &device,
        if flat { &[2, 1, 1, 0, 1, 1, 3, 1, 1] } else { &[2, 2, 2, 3, 1, 2] },
        None,
        (regions.bytes / 4) as usize,
        |list, args, count, out| {
            // SAFETY: all resources and pipeline objects outlive the queue submission.
            unsafe {
                let constants = plan(
                    (records, 12, false),
                    &fallback.layout,
                    &regions,
                    false,
                    out.GetGPUVirtualAddress(),
                    draws,
                    !flat,
                );
                record(
                    list,
                    &converter,
                    &constants,
                    args,
                    count,
                    commands.GetGPUVirtualAddress(),
                );
                list.ResourceBarrier(&[transition(
                    &commands,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT | if flat { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE } else { D3D12_RESOURCE_STATE_COMMON },
                )]);
                list.SetComputeRootSignature(&root);
                list.SetPipelineState(&pso);
                if flat {
                    let base = out.GetGPUVirtualAddress();
                    list.SetComputeRootShaderResourceView(5, commands.GetGPUVirtualAddress()
                        + u64::from(draws + FLAT_TABLE_OFFSET));
                    for (i, offset) in [0, regions.indices, regions.prims].into_iter().enumerate() {
                        list.SetComputeRootUnorderedAccessView(1 + i as u32, base + offset);
                    }
                    list.ExecuteIndirect(dispatch.as_ref().unwrap(), 1, &commands, 0, None, 0);
                } else {
                    list.ExecuteIndirect(&signatures.compute, records, &commands, 0, None, 0);
                }
            }
        },
    );
    let first = (regions.indices / 4) as usize;
    let expected = |groups: u32, width| {
        (0..groups)
            .flat_map(|group| {
                let base = 3 * group;
                [base + group % width, base + 1, base + 2]
            })
            .collect::<Vec<_>>()
    };
    if flat {
        assert_eq!(words[first..][..15], [0, 1, 2, 4, 4, 5, 6, 7, 8, 10, 10, 11, 14, 13, 14]);
    } else {
        assert_eq!(words[first..][..24], expected(8, 2));
        assert_eq!(words[first + 24..][..18], expected(6, 3));
    }
}

/// A mesh program of 64 lanes, 64 vertices of 8 dwords, 32 triangles.
fn layout(primitive_dwords: u32) -> victory_shader::emit::MeshLayout {
    victory_shader::emit::MeshLayout {
        threads: 64,
        max_vertices: 64,
        max_primitives: 32,
        vertex_dwords: 8,
        primitive_dwords,
    }
}

/// Three records of 2, 0 and 5 groups (12-byte records, 16 bytes apart);
/// the count says the first two only, or all of them without a count.
fn check(expanded: bool, count: Option<u32>, data: u64) {
    let Some(device) = device() else {
        return;
    };
    let layout = layout(if expanded { 4 } else { 0 });
    let regions = regions(&layout);
    let records = 3;
    let draws = records * COMPUTE_STRIDE;
    let args = [2, 3, 4, 0, 65_535, 65_535, 65_535, 0, 5, 1, 1, 0];
    let out_dwords = ((draws + records * draw_stride(expanded)) / 4) as usize;
    let words = run(
        &device,
        &args,
        (records, 16),
        count,
        |_| {
            plan(
                (records, 16, count.is_some()),
                &layout,
                &regions,
                expanded,
                data,
                draws,
                true,
            )
        },
        out_dwords,
    );
    let n = count.unwrap_or(records);
    let groups = [24, 0, 5].map(|g| g as u64);
    let grids = [[2, 3, 4], [0, 1, 1], [5, 1, 1]];
    let mut used = 0u64;
    let [vb, ib, pb] = layout.bytes(1);
    for i in 0..records as usize {
        let g = if (i as u32) < n { groups[i] } else { 0 };
        let c = &words[i * 10..i * 10 + 10];
        let address = |w: &[u32]| u64::from(w[0]) | u64::from(w[1]) << 32;
        assert_eq!(address(&c[0..2]), data + used * vb, "record {i}: u0");
        assert_eq!(
            address(&c[2..4]),
            data + regions.indices + used * ib,
            "record {i}: u1"
        );
        assert_eq!(
            address(&c[4..6]),
            data + regions.prims + used * pb,
            "record {i}: u2"
        );
        let grid = if g == 0 { [0, 1, 1] } else { grids[i] };
        assert_eq!(c[6], grid[0] | (grid[1] << 16), "record {i}: grid");
        assert_eq!(c[7..10], grid, "record {i}: dispatch");
        let at = (draws / 4) as usize + i * (draw_stride(expanded) / 4) as usize;
        let d = &words[at..at + (draw_stride(expanded) / 4) as usize];
        assert_eq!(address(&d[0..2]), data + used * vb, "record {i}: t0");
        let first = (used * 32 * 3) as u32;
        assert_eq!(
            d[2..6],
            [32 * 3 * g as u32, 1, first, 0],
            "record {i}: draw"
        );
        used += g;
    }
}

#[test]
fn indexed_records_get_their_own_output() {
    check(false, None, 0x1_0000_0000);
}

#[test]
fn expanded_records_get_their_own_output() {
    check(true, None, 0x1_0000_0000);
}

#[test]
fn records_past_the_count_run_empty() {
    check(false, Some(2), 0x1_0000_0000);
}

#[test]
fn output_addresses_carry_into_the_high_dword() {
    check(false, None, 0x1_ffff_ffe0);
    check(true, None, 0x1_ffff_ffe0);
}

#[test]
fn the_buffer_fits_its_regions() {
    for prims in [0, 4] {
        let l = layout(prims);
        let r = regions(&l);
        let [v, i, p] = l.bytes(r.capacity);
        assert!(r.indices >= v && r.prims >= r.indices + i && r.bytes >= r.prims + p);
        assert!(r.bytes <= BYTES, "{r:?}");
        assert_eq!(r.index_bytes, i);
    }
}

#[test]
fn parallel_batches_keep_order_and_skip_only_records_that_do_not_fit() {
    let Some(device) = device() else { return };
    let layout = layout(0);
    let mut regions = regions(&layout);
    regions.capacity = 67;
    let records = 70;
    let draws = records * COMPUTE_STRIDE;
    let mut args = [1u32; 70 * 3];
    args[63 * 3] = 8;
    let data = 0x1_0000_0000;
    let words = run(
        &device,
        &args,
        (records, 12),
        Some(69),
        |_| plan((records, 12, true), &layout, &regions, false, data, draws, true),
        ((draws + records * draw_stride(false)) / 4) as usize,
    );
    let mut used = 0;
    for i in 0..records as usize {
        let g = u32::from(i != 63 && i < 68);
        let command = &words[i * 10..][..10];
        assert_eq!(command[0], used * layout.bytes(1)[0] as u32, "record {i}");
        assert_eq!(command[7..10], [g, 1, 1], "record {i}");
        used += g;
    }
    assert_eq!(used, regions.capacity);
}

#[test]
fn legacy_single_record_uses_only_x_and_keeps_the_command_layout() {
    let Some(device) = device() else { return };
    let layout = layout(0);
    let regions = regions(&layout);
    let draws = COMPUTE_STRIDE;
    let words = run(
        &device,
        &[17, 0, u32::MAX],
        (1, 12),
        None,
        |_| plan((1, 12, false), &layout, &regions, false, 0x1_0000_0000, draws, false),
        ((draws + draw_stride(false)) / 4) as usize,
    );
    assert_eq!(words[6..10], [17, 1, 1, 0]);
    assert_eq!(words[12..16], [17 * 32 * 3, 1, 0, 0]);
}

#[test]
fn merged_indexed_commands_use_one_vertex_buffer_base() {
    let Some(device) = device() else { return };
    let layout = layout(0);
    let regions = regions(&layout);
    let draws = 256;
    let words = run(
        &device,
        &[2, 1, 1, 3, 1, 1],
        (2, 12),
        None,
        |_| {
            let mut constants = plan((2, 12, false), &layout, &regions, false, 0x1_0000_0000, draws, false);
            constants[15] |= 2 | (layout.max_vertices << 8);
            constants
        },
        (draws / 4 + 16) as usize,
    );
    let draws = draws as usize / 4;
    assert_eq!(words[draws..][..5], [192, 1, 0, 0, 0]);
    assert_eq!(words[draws + 8..][..5], [288, 1, 192, 128, 0]);
}

#[test]
fn adjacent_calls_read_sparse_gpu_offsets_and_keep_separate_capacity() {
    let Some(device) = device() else { return };
    let layout = layout(0);
    let regions = regions_for(&layout, 12);
    let draws = 256;
    let converter = make_variant(&device, true).unwrap();
    let run = |first: u32, second: u32| {
        run_with(
            &device,
            &[second, 99, 99, first, 12, 0],
            None,
            ((draws + FLAT_TABLE_OFFSET + FLAT_TABLE_BYTES) / 4) as usize,
            |list, args, _, out| {
                let mut constants = plan((2, 6, false), &layout, &regions, false, 0, draws, false);
                constants[15] |= 8;
                record(list, &converter, &constants, args, Some(args + 16),
                    unsafe { out.GetGPUVirtualAddress() });
            },
        )
    };
    let table = ((draws + FLAT_TABLE_OFFSET) / 4) as usize;
    let words = run(5, 6);
    assert_eq!(&words[..3], &[11, 1, 1]);
    assert_eq!(&words[table..][..3], &[5, 11, u32::MAX]);
    assert_eq!(&words[table + 64..][..2], &[0, 5]);
    // Seven groups could fit the pooled region, but would have been
    // skipped by the original single-call converter. Keep the second call.
    let words = run(7, 6);
    assert_eq!(&words[..3], &[6, 1, 1]);
    assert_eq!(&words[table..][..2], &[0, 6]);
}

#[test]
fn ordered_sparse_records_reuse_scratch_without_sharing_capacity() {
    let Some(device) = device() else { return };
    let layout = layout(0);
    let regions = regions_for(&layout, 6);
    let draws = 256;
    let converter = make(&device).unwrap();
    let words = run_with(
        &device,
        &[5, 7, 6, 8, 4, 0],
        None,
        (draws / 4 + 3 * 8) as usize,
        |list, args, _, out| {
            let mut constants = plan((3, 6, false), &layout, &regions, false, 0x1_0000_0000, draws, false);
            constants[15] |= 8 | 16;
            record(list, &converter, &constants, args, Some(args + 12),
                unsafe { out.GetGPUVirtualAddress() });
        },
    );
    assert_eq!(&words[..6], &words[2 * 10..2 * 10 + 6]);
    assert_eq!([words[6], words[16], words[26]], [6, 0, 5]);
    let draws = draws as usize / 4;
    let indices = 3 * layout.max_primitives;
    assert_eq!(words[draws..][..6], [0, 1, 6 * indices, 1, 0, 0]);
    assert_eq!(words[draws + 8..][..6], [0, 1, 0, 1, 0, 0]);
    assert_eq!(words[draws + 16..][..6], [0, 1, 5 * indices, 1, 0, 0]);
}
