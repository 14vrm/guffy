# Bittersweet with Vodka on Linux

Follow the [normal build, setup and launch procedure](../README.md). Keep
the same external Proton prefix, victory.toml, game directory, data and
cache paths. Back up saves before testing. No Vodka launcher is used.

## Sources

| Source | Revision | Role |
|---|---|---|
| Dany0443/bittersweet | `4eca90004e60a2455bc8511f2b68dac7670fe49e` | Linux host, CLI contract, configuration and prefix |
| skuza-oss/vodka | `6a4f304a73eb96a7ba3504a956ec93f4d6527614` | 0.7.7 engine and build inputs |
| cgz12345/vodka-legacy | `89e7e3bd9da594239dbc4f1847b14e68c8edd8ed` | vodka-dev overlay, NoMesh and Radeon fixes including `60cb75ed338b9c813d0e1154efd763af83b70464` |
| GPUOpen-LibrariesAndSDKs/FidelityFX-SDK | `7539ae8b6568ad29ed78a753404351daf3b5cca7` | Pinned shader includes |
| VGLALALA/vodka-rdna | `a87b524b5f56dd0c825354489a70adcac4f8b008` | Reviewed indirect count handling, already covered in Legacy |
| build-tequila/tequila | `1a2fce174b7a4941ddb85bd8ff78c4366dfba8e0133db2b4677b347755a51fc6` | Reviewed, no NVIDIA tuning imported |

Legacy replay produced source tree `70079f7bdda7a08a721dc3ca3af02e8d532137ec`.
The adapted engine lives in this repository. On a fresh build Cargo runs
`tasks/vodka-deps.py` to stage source dependencies under target. It needs
GitHub network access initially and verifies the overlay, staged tree and
individual FidelityFX files. Reference checkouts are unnecessary. Keep
case-sensitive paths and use Wine Z-drive paths for game files. The
nerofrizzy/Whiskey reference was unavailable during review.

## Linux boundary

The host probes the GPU and writes the environment via setup.sh. Proton
loads victory.exe. The Windows entry point loads Bittersweet configuration,
dispatches CLI commands and passes title execution to the Vodka CPU, memory,
HLE and GPU crates. VKD3D-Proton owns Vulkan device exposure, synchronization
and presentation. The runtime queries D3D12 options on that device.

* [Vodka PR 204](https://github.com/skuza-oss/vodka/pull/204)
  (`798d416d288cafa36635d412bbc560f5b99a5f51`) informed the Wine heap,
  worker stack and cross-compiler review. Keep portable allocation under
  Wine and clang-cl support. The NVIDIA sparse-resource workaround is
  inappropriate as a blanket Radeon default.
* [PR 1103](https://github.com/skuza-oss/vodka/pull/1103)
  (`07a7350d39cff64d7a018516490fa09ebf54ba10`) covers Opus SSE
  cross-compilation. Codec compilation stays in Cargo.
* [PR 1820](https://github.com/skuza-oss/vodka/pull/1820)
  (`ec85a6cb56581c7d5021e5c4dcccc56f24df0ed5`) supplies launcher
  logic. None of its installation, environment or launch code is needed.

## RX 5700

Use RADV, GE-Proton11-19 x86_64 with VKD3D-Proton 3.2, Series S and
a 1080p display. Start with asynchronous compute off, lazy graphics and
eager compute pipelines, VSync off for measurements and no frame generation.
Leave pipeline workers automatic. The one-worker diagnostic run has long
cold compilation times. FSR Balanced and exact internal resolution have
not been confirmed. Setup selects structured loop exits and joined control
flow edges for Navi 10. Do not force mesh, barycentric or DXR feature tiers.

When native mesh shaders are unavailable the translator emits compute
work to expand mesh groups into packed indices and per-vertex and
per-primitive data. The GPU recorder batches work, uses reusable output
buffers and orders writes before unpack reads. Generated vertex shaders
unpack the geometry for conventional rasterization with the pixel shader.
Indirect work uses GPU-prepared arguments and ExecuteIndirect. Barycentric
lowering avoids native barycentric instructions where unsupported.
Shader cache keys distinguish fallback modes. Ray queries can return
misses on tier zero. Radeon shadow shader replacements address packing
and lighting, but missed rays cannot provide accurate traced reflections
or occlusion. Check glass, shadow coverage and indoor exposure in game.

The residency policy tracks driver budget and pressure. The texture
budget limits streaming separately from total device use. The retention
policy checks physical, commit and texture headroom before keeping unused
mips. The suggested 2048 MiB reserve and 2048 MiB texture limit are
conservative starting values. Neither guarantees an 8 GiB process cap.

## Validation and benchmarking

A Ryzen 5 5600, 16 GB RAM, RX 5700 8 GB, Arch kernel 7.3.8-arch1-1,
Mesa RADV 26.3.2 and ext4 were used. Original Bittersweet exited during
world loading. GE-Proton11-12 with the new engine failed in compute PSO
creation. spirv-val found invalid control flow in dumped shaders. GE11-19
advanced through those pipelines with the same structured exit settings.
Logs on the port confirmed mesh emulation, barycentric fallback, RT tier
zero and shader replacement acceptance. A descriptor range warning
requires investigation. The loading screen is insufficient to validate
terrain, faces, lighting, shadows, water or steady-state performance.

Use separate test prefixes and save copies. Measure cold and warm caches
separately. Record the same save, route, weather, camera and output size
twice per setting, where safe. Leave async compute off on Navi 10 after the GPU reset below. Use
VICTORY_BENCH_CSV with a writable Wine path, record presented frame
intervals excluding loading and generated frames, and report total frames
over elapsed time, median, p95, p99, maximum and reciprocal mean of the
slowest 1% and 0.1%. Sample RSS, available RAM, swap, GPU busy and device
VRAM every two seconds. Device VRAM includes other clients. Compare
five-minute windows over 30–60 minutes and inspect logs for shader stalls,
allocation failures and device loss. Keep captures and logs outside Git.

### RX 5700 diagnostic run on 2026-12-18

The intermediate c0ba125 build used one pipeline worker, 2048 MiB texture
and commit settings, structured exits, joined edges and shader dumps.
Initial pipeline preparation lasted 1,424,394 ms. A subsequent 3D batch
was still compiling at the first world capture. Sky and buildings were
visible above a black foreground. At 14:22:55 UTC the log showed zero
compiling and zero waiting. At 14:26:43 UTC it reported 4,250 made and
1,338 loaded with the queue still empty. The following capture shows
the Prologue pause menu at 1920×1080. It cannot establish whether the
foreground recovered.

| Minute from launch | Main process RSS (GiB) | Total device VRAM (GiB) | World FPS reported by runtime |
|---|---:|---:|---:|
| 10 | 3.21 | 2.71 | loading |
| 26 | 4.48 | 5.19 | 18.4 |
| 30 | 5.27 | 5.93 | 28.2 |
| 32 | 5.79 | 6.77 | 15.4 |
| 35 | 5.78 | 6.46 | 17.9 |
| 36 | 5.80 | 6.16 | 22.2 |

The window was resized during the run. Diagnostics and a concurrent
release build affected the session. These samples cannot establish
fixed-resolution performance, memory stability, frame-time percentiles
or a comparison with the earlier engine. The baseline RSS sampler
missed the process name. The later 515263b clean release includes changes
to cache identity and mip retention that were absent from this run.

All 4,339 captured SPIR-V modules passed spirv-val for Vulkan 1.4 with
scalar block layout supported by this RADV device. Validation does not
check visual correctness. The clean release, isolated host launch
environment, 62 selected Windows GPU tests and the Windows cache CLI
parser test passed. Native workspace tests recorded 664 passes and 10
ignored tests. Clippy completed with warnings.

### First mission and Key Lento follow-up

The plane mission hit a breakpoint in the streaming pool exhaustion path.
The guarded constructor redirect checks the game build and call target,
limits growth to 32 MiB extra and preserves assertions. Series S went from
three slots to nine (+230,976 bytes). Set `VICTORY_STREAMING_POOL_GROWTH=0`
to diagnose with the original capacity. The player subsequently completed
the mission and landed the Dodo. A copy of the final save directory with
two game slots loaded at the house. This does not establish recovery of
the earlier failed save or identify which slot auto-load chose.

Use a regular release for timing. Refresh setup after updating the
planner. On Navi 10 it sets `VICTORY_LAZY_COMPUTE=0` to move compute
compilation into loading. Incomplete caches can still cause a long wait.
The mission session waited 282 seconds at the pipeline gate. A subsequent
warm house load waited 2.76 seconds there. These times exclude other
startup work. A restart still creates pipeline objects.

| 3D sample including menus and cinematics | Mean FPS | 1% low | Median ms | P99 ms | Worst ms | Mean PSO wait ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Earlier release, 30m36s until crash | 21.91 | 2.97 | 40.01 | 74.01 | 20059 | 12.45 |
| Mission retry, first hour | 13.24 | 3.80 | 80.23 | 130.37 | 12714 | 0.63 |

Full logs contained 302 and 3 compute stalls respectively, plus 70 and
55 no-depth graphics stalls. The sessions differed in duration, scenes,
window changes and cache state. Average performance fell despite fewer
pipeline waits. These runs cannot isolate a single cause.

| Retry minute from launch | RSS GiB | Device VRAM GiB | Available RAM GiB | Free swap GiB |
| --- | ---: | ---: | ---: | ---: |
| 10 | 4.21 | 6.44 | 4.55 | 1.72 |
| 30 | 3.77 | 5.86 | 4.04 | 0.81 |
| 60 | 4.07 | 6.15 | 3.04 | 0.83 |
| 70 | 4.14 | 6.21 | 3.11 | 0.55 |

Device samples include the desktop. Driver-reported local usage peaked
at 9.46 GiB during the first hour, above physical capacity. Host memory
pressure remains a concern. Monitoring has a gap near the start of play.

### Non-RT lighting on Wine

During the mission the fallback failed initialization with 0x80004005.
Radiance and diffuse counters stayed at zero. The Windows build now
compiles eleven default ambient compute variants with DXC. Wine uses
embedded DXIL when the pass, entry point and tuning match. Custom shader
constants may still require the failing runtime compiler. Three GPU tests
passed under Proton. Check for `ready=true` and continuing nonzero
radiance and diffuse counters during gameplay. Some render views were
unavailable at startup.

Reloading separate copies of the same two-slot save at 1920×1080
reproduced a black silhouette and colored glare with a diagnostic
`VICTORY_AMBIENT=0 VICTORY_AMBIENT_SPECULAR=0` override. With defaults
the character, walls and floor were visible. Windows were still bright.
The reflection stand-in lacks scene depth. The barn and post-flight
reflections need a repeat test. Some indirect executions were dropped
even with the pipeline queue empty. Their visual impact remains unknown.

Keep `VICTORY_ASYNC_COMPUTE=0` on this RX 5700. The async-on trial
logged an AMDGPU page fault on the game's vkd3d_queue thread at
19:23:57 local time. The GPU reset succeeded at 19:24:03 but the display
connection was lost. No valid async-on comparison was possible. The
faulting resource and cause are unknown. Avoid repeating on a live desktop.

With async off and default lighting, a 15-second stationary bedroom
sample (80–95 seconds in frames.csv) measured 19.07 FPS, 13.36 FPS
1% low and 57.93 ms P99. The diagnostic run had a different camera
angle and draw count. Do not infer a speedup from this comparison.

### RX 5700 performance follow-up

The Key Lento bedroom recording averaged 96.4% device busy across eight
two-second samples, with zero mean pipeline wait in the measured interval.
The CPU trace showed about 7,009 mesh batch recordings per second.
Ordinary builds now omit shared atomic updates used only by the mesh
statistics report. Diagnostic builds print those totals with the FPS
report. GPU commands, barriers and frame CSV counters are unchanged.

The Wine build precompiles 12 more DXIL shaders for the existing non-RT,
non-hybrid probe options from Legacy
[437b3c7](https://github.com/cgz12345/vodka-legacy/commit/437b3c7163bce970e115edd39ec970958bee0fa0)
and [984b886](https://github.com/cgz12345/vodka-legacy/commit/984b886a82bdc27ff72fc678d35bb697c55002a2).
All eleven original shaders matched the prior bytecode. The extra shaders
passed root signature checks and separate offline SPIR-V validation.
The RDNA1 NoMesh host plan selects a 64×36 diffuse probe grid and
retains 12 occlusion samples. Set `VICTORY_AMBIENT_PROBE_GRID=80`
after sourcing the environment to restore the 80×45 grid. The smaller
grid uses 2,304 probes instead of 3,600. It is a visual preference.
A 26-second Key Lento window sample averaged 21.12 FPS with the grid
at 64, versus 22.23 on the previous run at 80 with a slightly different
camera. The 30 FPS target remains open.

The title rendered at 1280×720 for 1920×1080 output. The first render
allocation now honors an explicit `VICTORY_RENDER_SCALE` or saved
`scaling_mode` for the title's own upscaler. The environment takes
precedence. Leave both at default for the tested resolution.

Test `VICTORY_AMBIENT_FAST_RESOLVE=1` separately for depth reuse. Leave
`VICTORY_AMBIENT_AO_TAPS` unset unless explicitly evaluating the 8 or 6
sample variants. Custom hold, floor or coherent gather settings can still
require runtime compilation. Legacy's [software renderer measurements](https://github.com/cgz12345/vodka-legacy/blob/89e7e3bd9da594239dbc4f1847b14e68c8edd8ed/docs/frame-pipeline-benchmark.md)
do not predict Navi 10 frame rates.

Other approaches reviewed include [LumeGX 1.0.8](https://github.com/gabztoo/LumeGX-RDNA1/tree/d9b9e5e787613f529fd77745aad0505a9972d2c5).
Its alternating mesh record buffers and 128-command batches use a
different allocation layout. Copying that limit would exceed this
engine's 64-bit slot masks. The existing memory manager already tracks
sustained waits close to the local budget. [Vodka RDNA shader replay](https://github.com/VGLALALA/vodka-rdna/commit/4e8aece66f123058644e9f98e3519a21d65f2b95)
shares stored shaders, which the current replay path already does.
Retaining more pipelines as in Tequila would add memory pressure on
this 16 GiB system.
