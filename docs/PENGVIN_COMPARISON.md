# PengVIn RDNA1 comparison

This is an interim comparison against [PengVIn-for-RDNA1 at 0dd61cb](https://github.com/bit-twins/PengVIn-for-RDNA1/tree/0dd61cbbc2172b580312b50c551c752cc0206806)
and Bittersweet at `3ffbdb1f2aeaf183f82c882732cb1bb8bda7a39d`. The local
Bittersweet checkout also had experimental index policy changes. The
[RDNA1 setup guide](GUIDE.md#patched-radv-on-rdna1) covers installation.

## Evidence and limits

The RX 5700 ran PengVIn with compute mesh, its private pager and the title's
1280×720 reconstruction to 1920×1080. Frame generation and RT were off.
Three HUD snapshots outside a shop showed 20 FPS with 1% lows of 14.7 to
17.6 FPS. The built-in route failed before a valid result. One earlier
attempt coincided with a reboot and a CPU hardware error. The successful
retry used a warm SSD cache and restricted initial CPU affinity.
These observations cannot establish an advantage over Bittersweet or
a 30 FPS result in dense areas.

GE-Proton11-19 mapped the imported library in a separate prefix. A device
probe with VKD3D-Proton 3.2 reported D3D12 OPTIONS3 barycentrics enabled
and OPTIONS7 mesh tier zero. No tier override was needed. Rendering,
performance and cutscene stability with the new driver still need testing.

## Implementation matrix

Paths in the PengVIn column are relative to `crates/pengvin-` and those in
the Bittersweet column to `crates/victory-`, except paths starting with
`apps/`, `tasks/`, `patches/` or `crates/`.

| Subsystem | PengVIn implementation | Bittersweet implementation | Preferred approach | Required changes | Status |
|---|---|---|---|---|---|
| RADV selection | `patches/mesa.patch` on Mesa 26.3.1 | `crates/bittersweet-host/src/plan.rs` build and env_file, `tasks/install_radv.py` | Private ICD for RDNA1 | Import and check manifest and library, isolate caches | Directly portable, device probe passed |
| Barycentrics | `vk/src/vk/context.rs` requests KHR feature | `gpu/src/host.rs` barycentrics_supported and require_shader_caps | Keep OPTIONS3 gate | Compare provoking vertex order, corners and per-primitive attributes in motion | Requires further benchmarking |
| Mesh expansion | `gpu/src/d3d12x/list/mesh_stream.rs` draw_stream | `gpu/src/mesh_emu.rs` flush_batch | Preserve compute fallback and conservative barriers | Compare dispatch and raster cost with matched captures | Requires further benchmarking |
| Scratch packing | `shader/src/spirv/mesh_stream.rs` MeshStream::new and group_bytes | `shader/src/emit/mesh_emu.rs` output_mask, `shader/src/emit/mod.rs` translate_mesh_output_pruned | Retain known pixel reads and position guards | Test linked packing with the matching unpack shader | Requires further benchmarking |
| Batching | `gpu/src/d3d12x/list/commands.rs` batch_stream, known_groups | `gpu/src/mesh_emu.rs` flush_batch, slot pool | Reserve by actual group counts for eligible direct calls | Preserve predicate, side effects, indirect bounds and retirement | Portable with adaptation |
| Address mapping | `apps/pengvin/src/stream_pager/backing.rs` ProviderBacking::ready_memory, `vk/src/um.rs` map_gpu_only_keep_cpu | `gpu/src/pager.rs` open, `gpu/src/pieces.rs` make | Keep separate D3D12 addresses | Identity VA and private page binding require native memory management | Requires architectural changes |
| Mixed host blocks | `apps/pengvin/src/stream_pager/startup.rs` give_host_only_ram, upstream ad2cc24 | `gpu/src/streamed.rs` give_up, `gpu/src/pieces.rs` gpu_written | Respect the authoritative copy | Whole-block RAM restoration risks stale GPU writes | Incompatible |
| Reuse | `apps/pengvin/src/stream_pager/startup.rs` reuse_fence | `gpu/src/pieces.rs` go_up and take_into, `gpu/src/host.rs` pieces_send | Preserve generation checks and retained pins | Trace recorded lists across release and submission | Requires further benchmarking |
| Heap pressure | `gpu/src/pager_vram.rs` refresh_budget and release_free_slabs | `gpu/src/sparse.rs` idle_timeout_us, `gpu/src/heaps.rs` trim_idle | Prefer idle chunks on nearly empty heaps | Measure whole heaps returned and remap costs | Portable with adaptation |
| Shadow twins and masks | `vk/src/vk/image/shadow.rs` NativeImage::shadow_pair, `gpu/src/d3d12x/list.rs` | `gpu/src/barriers.rs` and D3D12 views | Retain explicit D3D12 transitions | Private creation and quad-mask calls require native Vulkan or VKD3D changes | Requires architectural changes |

## Mesa boundaries

The driver patch includes the [provoking vertex correction](https://github.com/bit-twins/PengVIn-for-RDNA1/commit/dbe7ee6990977aa9c491e91838e1c1d96f20431d).
The standard barycentric extension is usable through VKD3D. The private
device functions registered in Mesa's `src/amd/vulkan/radv_device_memory.c`
require explicit calls. Loading the library does not enable ordered page
remapping, paired shadow images, quad masks or private profiling.
The GFX11 occupancy and wave-size changes cannot be assumed to benefit
GFX10.1. The tested Mesa base is `fec8830e9c94b1d67f3d8469467d5529fb2978cd`.

## Linked mesh output packing

The optional `VICTORY_MESH_PACK_OUTPUTS=1` experiment adapts the scratch
layout used by PengVIn's `MeshStream`. It is off by default. In
`crates/victory-shader/src/emit/mesh_emu.rs`, `linked_packing` trims
unused trailing components and checks that each pixel input still reads
the same lanes. Position guards stay intact. The compute writer and
vertex unpacker change together. The host keeps the original pair if
the layout is unsupported or pipeline creation fails. Packed shaders
use a separate cache key.

Offline replay of 251 linked pairs produced 213 smaller layouts and
38 fallbacks. All 426 new compute and vertex shaders passed DXIL
validation. The vertex output signatures matched the originals.
Counting one group per eligible pair, scratch requirements fell from
3,803,648 to 3,489,280 bytes (8.27%). Actual VRAM use depends on group
counts and arena allocation. Gameplay speed and image quality still
need validation.

## Next measurements

Use separate caches and copies of one save. Keep 720p internal resolution,
1080p output, grid 64, title reconstruction, frame generation off and async
compute off. Compare three warm runs of each route with matching camera
positions. Report dense driving separately from stationary interiors.
Inspect shadow edges, faces, reflections and foliage. Collect frame times,
GPU waits, memory growth, swap activity and faults for 90 minutes before
making a stability claim. Historical captures are useful for ranking
candidate work but cannot substitute for this comparison.

## RX 5700 house tests

PengVIn at `0dd61cb` packs a compute mesh stream. Bittersweet tested
linked packing separately from command recording changes on Navi 10.
The test used Series S, 720p internal rendering, 1080p output, grid 64,
no frame generation, no async compute and DRED markers enabled. Each
launch read the same copied manual save. The packed run created 2,154
packed pipeline instances. Summing one group per instance gave 10.18%
less scratch space. Its camera faced the TV and averaged 3,909 mesh
items per frame versus 3,189 in the first control. The 26.0 and 26.4 FPS
results cannot isolate packing. It stays off by default.

A separate Bittersweet optimization in `3cb09f8` reuses the oldest trace
string and encodes short markers inline. The table includes frames with
3,150 to 3,249 mesh items from 25-second CPU profiling windows, filtering
out much lighter idle camera shots. The two control windows came from
separate launches. The revised windows came from one launch.

| Window | Frames in range | Rendered FPS | Median frame (ms) | P99 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Control 1 | 444 | 26.28 | 37.42 | 52.80 |
| Control 2 | 388 | 27.07 | 36.40 | 48.50 |
| Marker reuse 1 | 451 | 27.15 | 36.33 | 51.34 |
| Marker reuse 2 | 265 | 27.89 | 35.60 | 46.91 |

Unfiltered, the first control and first revised windows averaged 26.41
and 27.48 FPS with 3,189 and 3,185 mesh items per frame. P99 went from
53.26 to 53.91 ms. Both had zero pipeline wait time. Idle animation,
traffic and sampling variability limit this comparison. Sustained gains
in dense areas and improved tail latency remain unverified.
