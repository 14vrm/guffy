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

## December 24 source review

The reference for the CPU changes is [PengVIn AMD a430b20](https://github.com/bulletforce885-commits/pengvin-amd/commit/a430b208107df142c894eb79c8bb25100884753a),
reviewed through `b2ccf8311e6f7f020493883125d992e942cca489`.
The low-end reference is [3846781](https://github.com/LuckyVand/PengVIn_AMD_Low_End_PC/commit/3846781c87f1c64445717610ce8c1c95a5fcae24).
The machine reported 8,573,157,376 bytes for both total VRAM and CPU-visible VRAM.

| Subsystem | PengVIn implementation | Bittersweet implementation | Preferred approach | Required changes | Status |
| --- | --- | --- | --- | --- | --- |
| Worker wakeups | AMD fork, `apps/pengvin/src/title/native_jobs/ready.rs`, `wake_capped` limits simulation signals and helper spillover | `apps/victory/src/hooks/simulation.rs`, `wake` limits signals only for queue zero with eight workers | Preserve subrender scheduling | Repeat under crowd load | Opt-in |
| Pool locks | AMD fork, `crates/pengvin-game/src/x3d_fixes.rs` verifies a mask before skipping locks | `apps/victory/src/hooks/pool.rs`, `worker` checks the pending bit before locking | Serialize active work with recursive entry | Compare repeated loads against lock-only mode | Opt-in |
| GPU placement | Low-end fork, `crates/pengvin-vk/src/vk/memory.rs`, `targets_on_card` checks `card_unreached` | D3D12 heaps through VKD3D and a fully CPU-visible BAR on this machine | Keep current placement | Test on hardware with restricted visibility before changing heap selection | Not applicable to this RX 5700 setup |
| Reuse fences | AMD fork, `crates/pengvin-gpu/src/pager_vram.rs`, `after_active_submits` can include unsubmitted lists | `crates/victory-gpu/src/host.rs`, `retire` covers submissions and `HostList::keep` retains list references | Preserve both forms of ownership | Trace allocation reuse separately from COM object lifetime before shortening any wait | Requires further investigation |
| Decoded storage | AMD fork, `crates/pengvin-hle/src/modules/dstorage/blocks.rs`, `one_keep` avoids duplicate decoded entries | `crates/victory-hle/src/modules/dstorage/store.rs`, `Store::share` retains the decoded buffer after a successful destination write | Charge its full capacity against the writer budget | Measure cold streaming separately | Implemented |
| Submission scratch | AMD fork, `crates/pengvin-gpu/src/d3d12x/sync.rs` reuses queue storage | `crates/victory-gpu/src/list/thin.rs`, `submitted` recycles three vectors per thread | Release all handles and discard capacities over 256 | Verify nested submission and oversized batches | Implemented |
| Cache pruning | RDNA1 `a3b264b0e1543043136cd9cedaf39c0a35bc66fd`, `crates/pengvin-gpu/src/d3d12x/object_store/catalog/prune.rs` uses indexed SQLite queries and eight-row write batches | `crates/victory-gpu/src/pipeline/manifest.rs`, `load_from` and `flush_loaded` handle versioned binary manifests | Keep the binary format | Exclude only settings that cannot affect a pipeline description | Different storage model |
| Simulation cadence | PengVIn `66d550ab` and `ebcfd966`, `apps/pengvin/src/title/native_jobs/entity_rates/crowd.rs` and `crowd/unwatched.rs` distribute offscreen work and protect synchronized groups | `apps/victory/src/hooks/crowd.rs` checks eligibility in `share` after distribution | Keep group updates and all camera and physics completion paths intact | Allow a one-frame delay beyond 50 m after nine hidden frames with `VICTORY_CROWD_OFFSCREEN=1` | Adapted, experimental |
| Shader loops | Upstream `3480e177b5be277a4793831587646ad2d8e77d5f` spans several compiler and renderer changes including SPIR-V lowering | Bittersweet emits DXIL for VKD3D | Keep existing loop guards | Isolate an affected program and compare emitted control flow before attributing a freeze to a compiler pass | Unverified on Navi 10 |
| Vehicle history | RDNA1 `c3d2eb2` and `dd89cad`, `crates/pengvin-vk/src/vk/dlssg/vehdis.comp` and `vehdis.rs` target generated frames | Native TAAU benchmark has frame generation disabled | Keep native measurement independent | Evaluate only in a separate frame generation test | Outside this benchmark |

The RDNA1 reference was fetched through `7feb4fb4aafb3ddaca28fe4f3cf2649814ff135b`.
Upstream PengVIn's unstable branch had advanced from `876533ab` to
`772690b089b8a168ff2a3c9e80ecfc8ea78d8c81`. No measured gains from
these forks are assumed to transfer to the RX 5700.

### Related Vodka changes

The source review used [Vodka 0.9.2](https://git.gtahub.st/skuza/vodka/commit/330ec3044bb28214297d22537148ecd81efd78fd)
and [Vodka RDNA 1.5.0-pre.3](https://git.gtahub.st/VGLALALA/vodka-rdna/commit/84034f3640bd9ada041d774323a9e817baae41ce).
The compatibility changes below preserve the Proton launcher.

| Area | Source | Bittersweet path and decision |
| --- | --- | --- |
| Wine remapping | `ac00bbb8c03eb25766e743aa7769d7e1ffa6e313` | `crates/victory-hle/src/modules/xmem.rs`, `XMemAllocatePhysicalPages` reserves sections under Wine and commits through a private view. Alias pool pages still commit on demand. Set `VICTORY_WINE_RESERVED_PAGES=0` to compare the prior path. |
| Shader writes followed by readback | `c73e23335727266c369837da9c7c450649666c2b` | `crates/victory-gpu/src/copyback/readbacks.rs`, `record` scopes the copy dependency to each source through `barriers::around_buffer_reads`. The before and after barriers reuse one buffer list. |
| Incomplete mip growth | `bc51c2dc99eb97bc08b1ca208795b76b72598be1` | `crates/victory-gpu/src/mips.rs`, `level_delta`, `read_levels` and `complete` already track missing levels and preserve complete textures. Keep the existing implementation. |
| Presentation | `2c42a212c8a0a4edd84b3a2c0101829ab775dbdb` | Upstream `frame/cadence.rs` shares a deadline between flip and present. Bittersweet uses the event clock in `crates/victory-gpu/src/frame.rs`. A capped comparison needs a route with headroom and separate measurements of deadline misses. |
| Water motion | `19c7c9ff951e7d0f0a60262fe501281d14b58ab8` | Upstream `water_order.rs` requires build-specific rotation and writer hooks. Deferred pending compatibility checks and a reproducible water route. |
| Headlights | `c4ef4b5806c4936ccaf7a7dfa57b09abc83ed099` | `crates/victory-gpu/src/resource.rs` translates format 118 to 45. `pipeline/host.rs` reads the rasterizer and depth subobjects independently. Scaling the integer bias requires preserving the original format across both orderings and checking nighttime shadows. Deferred. |

The two Wine remapping modes passed 4,000 join and cut pairs each under
Proton with concurrent readers and a writer. The regression test in
`crates/victory-gpu/src/copyback/readbacks/tests.rs` verified 64 distinct
shader results copied immediately after dispatch on the RX 5700. It
serializes the test bindings explicitly because the Wine compiler may
drop an embedded root signature. These tests do not establish the cause
of any previous mission crash.

### CPU scheduling and allocation trials

Five 48-second warm-cache samples used the same copied street save and
camera on the Ryzen 5 5600 and RX 5700. Series S used the game's own
1280×720 upscale to 1920×1080 with frame generation off. The two original
runs preceded the submission and storage changes. All runs included the
same local renderer edits. The pool and wake options were tested separately.

| Build and option | FPS | 1% low FPS | P99 ms | Mesh items/frame |
| --- | ---: | ---: | ---: | ---: |
| Original | 26.74 | 15.09 | 53.74 | 5,259 |
| Original with seven-worker wake limit | 27.08 | 15.99 | 52.49 | 5,407 |
| Buffer reuse | 26.09 | 16.74 | 54.96 | 5,435 |
| Buffer reuse with pool guard | 26.83 | 16.37 | 50.26 | 5,350 |
| Buffer reuse with seven-worker wake limit | 26.60 | 15.98 | 51.06 | 5,292 |

The wake limit improved average FPS in both pairs. The second pair had a
lower 1% low with the limit and the average advantage reversed when grouped
by comparable mesh counts. Keep both scheduling controls optional. The
captures showed the character, car, street and shadows intact. All runs
reported about eight dropped draws per frame and zero pipeline wait frames.
These samples cannot isolate cold cache write costs, establish mission
stability or predict performance in heavy traffic.

### Follow-up CPU trials on the Ryzen 5 5600

Each pair used 48 seconds of warm street gameplay, a copied save, the
Series S profile and the game's own 1280×720 to 1920×1080 reconstruction.
Frame generation and async compute stayed off. Compare within each pair.

| Configuration | FPS | 1% low FPS | P99 ms | Process CPU ms/frame |
| --- | ---: | ---: | ---: | ---: |
| Original queue | 27.73 | 16.24 | 50.73 | 334.12 |
| Lazy fence scan and reusable retirement buffers | 27.31 | 15.95 | 53.79 | 342.04 |
| Original mixer | 26.91 | 15.07 | 58.02 | 340.77 |
| PengVIn AMD mixer | 26.26 | 14.82 | 58.85 | 347.01 |

CPU time sums the process threads. The queue experiment was removed.
The regression test for writes behind a blocked fence remains. The mixer
in `apps/victory/src/hooks/mixer.rs` remains opt-in for comparison.
Matching mesh counts in 100-item bins with at least 20 frames per run
gave 27.21 FPS with the original mixer and 26.37 FPS with the AVX2 mixer.
These single pairs do not establish a repeatable improvement.

CPU samples reached all four mixer paths. Both mixer runs reused 4,408
pipeline blobs with zero shader misses. Both showed active audio streams.
The focus check skipped both mixer screenshots. The tests did not verify
audible quality or long-session dropout recovery.
