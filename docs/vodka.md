# Vodka runtime integration

These engineering notes cover source revisions, Linux adaptations and
measurement methods. For installation, see the [README](../README.md).
For hardware recommendations and gameplay results, see the
[compatibility report](STATUS.md).

## Source revisions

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

## Linux integration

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

## Rendering on the RX 5700

Use RADV, GE-Proton11-19 x86_64 with VKD3D-Proton 3.2, Series S and
a 1080p display. Start with asynchronous compute off, lazy graphics and
eager compute pipelines, VSync off for measurements and no frame generation.
Leave pipeline workers automatic. The one-worker diagnostic run has long
cold compilation times. The tested title upscaler rendered at 1280×720
for 1920×1080 output. FSR Balanced remains unverified.
Setup selects structured loop exits and joined control flow edges for
Navi 10. Do not force mesh, barycentric or DXR feature tiers.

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

## Optional simulation controls

Both controls default to the original game behavior. They check the game
build and the target routine before installation. Neither changes pipeline
cache identity. Set one at a time before launch and unset it to revert.

* `VICTORY_JOB_WAKE_MAX=7` limits each wake on the eight-worker simulation
  queue to seven workers. Values 1 through 8 also limit spillover to helpers.
  Small jobs keep their original wake count. This leaves render and storage
  worker counts alone.
* `VICTORY_FWPOOL_PEEK=1` skips empty slots before taking a recursive lock
  on load pool work. Use `lock` to serialize every slot for comparison.
  Check the runtime log for `pool worker guard installed` and
  `empty pool slot avoided lock`. An uneventful load alone cannot confirm
  that a previous crash is fixed.

## Experimental offscreen crowd scheduling

Set `VICTORY_CROWD_OFFSCREEN=probe` to sample the scheduling decisions
without changing updates. Use `1` for the experiment and unset the variable
to restore the original scheduler. Neither mode changes shader cache identity.

After the game distributes simulation work, Bittersweet can postpone a
pending pedestrian update by one frame. The pedestrian must be more than
50 meters from the player and outside all tracked views for nine consecutive
frames. Entity and frame parity stagger the requests. Nearby people,
multi-person groups, forced updates and the player keep the game schedule.
Distant combatants can still be delayed if they pass all eligibility checks.
Crowd density, traffic, rendering distances and graphics settings stay unchanged.

Check `crowd: offscreen pass totals` in the runtime log. Each line samples
one frame every 240 frames. `hidden` counts pedestrians past the visibility
grace period. `eligible` counts the subset that passed the remaining checks
on that frame. Compare repeated runs with the same street save and camera,
and check motion when turning quickly or approaching a crowd.

### Busy street measurements

The original scheduler remains the default. On a Ryzen 5 5600 and RX 5700,
two 48-second samples per setting from the same stationary street save gave
the following means. Series S used the game upscaler at 1280×720 with
1920×1080 output and frame generation off. The scene averaged about 7,450
mesh items per frame. Pedestrians and traffic varied between loads.

| Simulation policy | FPS | 1% low FPS | P99 frame time |
| --- | ---: | ---: | ---: |
| Original | 23.08 | 12.17 | 77.42 ms |
| Offscreen delay | 23.01 | 10.88 | 77.30 ms |
| Six workers per wake, original cadence | 22.86 | 11.51 | 77.95 ms |

Neither experiment consistently improved FPS. A 286 ms frame during the
second delay run coincided with a pipeline wait. These short samples cannot
isolate the effect on rare stalls or establish animation quality in motion.

## Experimental CPU audio mixing

Set `VICTORY_NATIVE_MIXER=1` before launch to test four routines from
PengVIn AMD on an x86-64 processor with AVX2 and FMA. The experiment
covers clearing a block, computing speaker gains, distributing levels
and filtering audio. It leaves Opus decoding, audio device selection
and audio thread scheduling unchanged. Native libopus is already the
default decoder.

The log should contain `native mixer: AVX2 hooks installed` with
`installed=4` for a complete installation. A different game build or
signature leaves the original routines in place. An individual detour
failure can result in fewer than four hooks. Speaker level distribution
requires a working speaker gain fallback. Unset the variable and relaunch
to restore the original mixer. This setting does not change the shader
cache identity.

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
twice per setting, where safe. Keep async compute off on Navi 10. Set
`VICTORY_BENCH_CSV` to a writable Wine path. Record presented frame
intervals excluding loading and generated frames, and report total frames
over elapsed time, median, p95, p99, maximum and reciprocal mean of the
slowest 1% and 0.1%. Sample RSS, available RAM, swap, GPU busy and device
VRAM every two seconds. Device VRAM includes other clients. Compare
five-minute windows over 30–60 minutes and inspect logs for shader stalls,
allocation failures and device loss. Keep captures and logs outside Git.

Use [frame_stats.py](../tasks/frame_stats.py) to summarize one continuous
scene. Pass the Linux path to the CSV and the start and end times in elapsed
seconds. For a recording saved at `Z:\tmp\frames.csv`, this example
measures seconds 60 through 90.

```bash
python3 tasks/frame_stats.py /tmp/frames.csv 60 90
```

For a GPU timing capture, set `VICTORY_CARD_TIMES=1` alongside the
benchmark CSV setting. Pass the matching phases file from the same run.

```bash
python3 tasks/frame_stats.py /tmp/frames.csv 60 90 --phases /tmp/frames.phases.csv
```

The GPU summary includes only reports with both timestamp boundaries
inside the scene. Each mean is weighted by the frames reporting that
phase, with its coverage shown alongside it. Some phases are nested, so
adding them can double-count time. Compare runs with the same profiling
options. GPU timestamps add overhead.

### Diagnostic run on 18 December 2026

The intermediate `c0ba125` build used one pipeline worker, 2048 MiB texture
and commit settings, structured exits, joined edges and shader dumps.
Initial pipeline preparation lasted about 24 minutes. A subsequent 3D batch
was still compiling at the first world capture. Sky and buildings were
visible above a black foreground. At 14:22:55 UTC the log showed zero
compiling and zero waiting. At 14:26:43 UTC it reported 4,250 made and
1,338 loaded with the queue still empty. A later capture showed the
Prologue pause menu at 1920×1080. It did not establish whether the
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
missed the process name. The later `515263b` clean release includes changes
to cache identity and mip retention that were absent from this run.

All 4,339 captured SPIR-V modules passed spirv-val for Vulkan 1.4 with
scalar block layout supported by this RADV device. Validation does not
check visual correctness. The release build, isolated host launch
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
logged an AMDGPU page fault on the game's `vkd3d_queue` thread. The GPU
reset six seconds later, but the display connection was lost. No valid async-on comparison was possible. The
faulting resource and cause are unknown. Avoid repeating on a live desktop.

With async off and default lighting, a 15-second stationary bedroom
sample (80–95 seconds in frames.csv) measured 19.07 FPS, 13.36 FPS
1% low and 57.93 ms P99. The diagnostic run had a different camera
angle and draw count. Do not infer a speedup from this comparison.

### RX 5700 performance analysis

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

### Shader compilation and Key Lento trials

The DXIL optimizer revisits a block when a successor's live-in set
changes. It retains the original traversal order and 16-sweep limit.
A native Linux release test translated the seven largest shader
containers in the local creation history on two cores, swapping the
cores between trials. The old and new compilers ran concurrently.
With guard trimming off, elapsed translation time went from 28.40 to
27.08 seconds and from 27.22 to 26.83 seconds. Output sizes agreed.
These figures measure compiler work only. They exclude driver pipeline
creation, game loading and rendering.

`VICTORY_TRIM_GUARDS=1` enables the optional inactive-lane analysis
adapted from [SonicRaT's translator](https://github.com/gabztoo/LumeGX-RDNA1/commit/6548792377643992ffc11137d0af73d24f44a40f).
It removes the selection of a register's prior contents only when
inactive lanes cannot observe them. Resource and cross-lane reads
require conservative handling. The analysis skips large programs,
complex joins and split-wave paths. An unbounded experiment made a
single 79 KB shader take 34.3 seconds versus 7.7 seconds on the
original compiler. With limits, the revised compiler took 26.1 seconds
for the seven largest shaders with the switch on and 26.2 with it off.
The switch participates in translation cache identity. Changing it or
rebuilding translator sources can trigger substantial preparation work.

At 1080p output, grid 64 and async compute off, two 26-second bedroom
window samples on the prior runtime gave the following results.

| Upload path | FPS | 1% low | P99 ms | Worst ms |
| --- | ---: | ---: | ---: | ---: |
| Default | 21.12 | 18.45 | 52.33 | 61.51 |
| Graphics scatter | 20.86 | 19.08 | 51.42 | 53.62 |

Keep graphics scatter off by default. Neither sample recorded a pipeline
wait. A separate depth packing trial recorded no packed pipelines, so
its 21.66 FPS from a different camera cannot be attributed to packing.

A second compiler change reuses loop edge counts during wave uniformity
analysis and uses integer hash tables for internal value lookups. Paired
CPU trials against the preceding optimizer measured 29.21 to 25.97
seconds and 30.36 to 27.65 seconds on the same seven large shaders.
The benchmark preceded removal of an unused loop header field. The
final source passed the shader tests. Gameplay below predates this
second compiler change.

### Key Lento validation at revision 693fa5c

The experimental indoor trial enabled guard trimming and selective compute
preparation (`VICTORY_LAZY_COMPUTE=1`) with an isolated translation
cache, saved pipeline history and some existing driver blobs. Keep
both experiments off by default. Initial preparation took about five
minutes for 2,334 pipelines with 3,262 shader misses. Another queue
of 1,822 appeared during loading. The warm restart reused 3,268 shader
lookups with zero misses and drained the startup queue in about 11
seconds. That restart ended at account selection.

A 30-second sample facing the bedroom window measured 23.32 FPS, 19.55 FPS
1% low, 42.71 ms median and 47.61 ms P99. Peak process RSS was
7.06 GiB and device usage peaked at 6.38 GiB. The GPU averaged 97%
busy. A graphics pipeline stall of 84 ms occurred during world entry.
No pipeline wait was recorded in the stationary sample. The camera
and draw count varied from the earlier control. Windows remained
bright and the host reported eight dropped indirect executions per
frame. This is a single short sample below the 30 FPS target.

### RX 5700 queue and wave size experiments

Two more 30-second window samples used the same starting save, 1280×720
rendering, 1920×1080 output and a 64×36 lighting grid. Frame generation
and runtime async compute stayed off. Each row is a single run.

| Per-process RADV setting | FPS | 1% low FPS | P99 ms | Graphics engine ms/frame |
| --- | ---: | ---: | ---: | ---: |
| `RADV_PERFTEST=cswave32,gewave32` | 22.95 | 20.53 | 47.58 | 38.09 |
| `RADV_EXPERIMENTAL=transfer_queue` | 22.60 | 18.67 | 48.66 | 40.58 |

Linux DRM process counters showed 4.45 ms/frame on the compute engine
in the wave-size trial. With the transfer queue exposed, DMA accounted
for 4.05 ms/frame and compute fell to 0.002 ms/frame. Engines can overlap,
so these times cannot be added to predict frame time. Graphics alone
exceeded the 33.33 ms budget in both runs. Neither setting improved
average FPS over the earlier window sample. Both remain unset by default.

### Descriptor lookup and repeat visits to Key Lento

The translator now builds a per-program index on the first descriptor
size query. Later queries, including those for equivalent loads, reuse
the first matching image or buffer instruction, with scalar reads as
a fallback. The index expires with the program.

Two native Linux release trials compared `5f3bb61` with `af5da12` on the
seven largest recorded shaders, swapping CPU cores between trials.
With guard trimming disabled, translation took 22.34 versus 20.24 seconds
and 22.74 versus 20.22 seconds. With trimming enabled, two more trials took
22.20 versus 20.33 and 21.99 versus 19.81 seconds. The DXIL lengths and
hashes matched for all seven programs within each pair. These timings
exclude pipeline creation.

The following gameplay samples used the **existing guard-trimming build**
from the earlier Key Lento test. They do not measure the new translator.
Each run started from a separate copy of the same save, with a shared
benchmark cache, 1080p output, 64×36 probes and selective compute preparation.
Each sample covers 30 seconds standing in the bedroom.

| Trial | View | FPS | 1% low | P99 ms | GPU busy |
| --- | --- | ---: | ---: | ---: | ---: |
| Repeat | Adjoining room | 19.48 | 15.82 | 56.35 | 98.5% |
| Mesh compaction | Window | 21.28 | 17.93 | 51.76 | 97.9% |
| Medium settings | Window | 22.72 | 16.76 | 49.48 | 98.1% |
| Same settings, warm restart | Window | 22.50 | 19.33 | 50.67 | 95.9% |

The medium trials requested medium sun, local and grass shadows, global
illumination, mirrors, reflections, tessellation and volumetrics. Those
settings are experimental. Camera and draw counts varied, especially
in the adjoining-room view. Neither experiment justified a default change.

#### SATA SSD and DirectStorage workers

The adjoining-room repeat used four workers. A second run with
`VICTORY_DSTORAGE_WORKERS=1` averaged 19.49 FPS with a 16.41 FPS 1% low
and 56.63 ms P99. All 584 frames in the 30-second sample reported zero
pipeline wait. GPU utilization averaged 98.6% across 16 readings from
part of that interval after a monitor interruption. The room darkened
during the run. Lighting and draw counts varied between samples.

The first log report above 1,000 draws per frame appeared roughly
32 seconds after render phase completion with one worker and 27 with four.
This is a rough loading indicator from periodic reports. A single pair
cannot establish a loading penalty. The workers also decompress data,
and the runtime clamps explicit counts to 1–64. These results give no
reason to override the automatic worker count on this SSD.

#### Pipeline waits on entry

On first entry with the medium settings, six waits across four pipeline
keys coincided with a 497 ms frame. Worker waits overlap and cannot be
added to estimate frame duration. All four keys appeared in the recorded
draw and compute histories. On restart, no pipeline wait was recorded
through the end of the sample. A separate 2.04 s hitch in the first run
and a 282 ms frame during repeat entry both had zero recorded pipeline
wait. Neither stationary sample showed any pipeline waits.
Bright windows and dropped indirect draws remain unresolved.

### GPU cost at half internal scale

A diagnostic run with the same guard-trimming executable rendered at
960×540 for 1920×1080 output. The test kept 64×36 probes, disabled async
compute and frame generation, and used separate save copies. The copied
settings requested low sun, local, soft and grass shadows, low volumetrics
and volumetric lighting, two screen-space samples, and medium reflections,
mirrors, global illumination and tessellation. The bedroom windows still
appeared bright. The normal internal resolution remains 1280×720.

| Change from that configuration | View | FPS | 1% low | P99 ms |
| --- | --- | ---: | ---: | ---: |
| None | Window | 24.38 | 19.68 | 46.62 |
| Mesh output pruning requested, zero pruned draws | Window | 23.80 | 20.86 | 46.73 |
| VKD3D `no_staggered_submit` | Adjoining room | 20.52 | 17.28 | 53.93 |
| Object detail distance `lod_scale = 0.5` | Adjoining room | 20.82 | 15.36 | 57.19 |

The adjoining room required around 8,000 draws per frame versus 6,000
facing the window. These samples cannot isolate the effects of submission
scheduling or detail distance. None reached 30 FPS. In a separate window
run with GPU timestamps and per-pipeline mesh labels, the last five
reports showed 4.30–4.76 ms per frame between lists behind copy-queue
waits. Instrumentation reduced throughput to 19.39 FPS. That interval
does not establish how much time a queue change could save.

To check the same intervals on a captured frame CSV, run the following
from the repository root. Times are seconds since the first recorded frame.
Check that the scene actually matches before reusing these intervals.

```bash
python3 tasks/frame_stats.py frames.csv 50 72
python3 tasks/frame_stats.py frames.csv 72 102
```

The scheduling trial logged a 1,064.8 ms entry frame with 1,988.0 ms of
aggregate pipeline wait across workers. The affected key was present in
the draw history afterwards. All five stationary samples reported zero
frames with pipeline waits. The tool excludes missing wait samples from
both groups. `pso_samples` counts frames with a recorded wait value.

### AMD positive-zero clamps

For a maximum with a literal positive zero, the AMD shader translator
uses the absolute value of the maximum to resolve the sign of zero.
The numeric operand wins when the other input is NaN. Negative-zero
constants alone and minimum operations retain their original handling.

On an RX 5700, a native Vulkan test compared the original and revised
clamp over 262,144 inputs including both zeros, subnormals, infinities
and NaNs. The outputs matched bit for bit. Three locally translated
shaders passed DXIL validation. One compute shader shrank from 52,996
to 52,476 bytes.

For an offline compiler comparison, the same change was applied at 50
sites in a matching SPIR-V capture with descriptor bindings remapped
for a standalone Vulkan pipeline. RADV reported 4,191 instructions
versus 4,345 before, with 100 vector registers in both cases. These are
compiler statistics. Gameplay FPS and image quality with the new
translator remain unverified.

#### In-game check of the clamp operation

A follow-up used the existing guard-trimming executable with GPU
timestamps, 1280×720 rendering, 1920×1080 output and the earlier
Key Lento bedroom save. VKD3D logged loading one SPIR-V override
in each trial. Both used the original runtime descriptor layout.
The test changed only the 50 clamp sites in the experimental module.
This exercises the shader operation independently of the Windows build.

| Override | View | Shader ms | FPS | 1% low FPS | P99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Original capture | Window | 2.205 | 17.01 | 14.93 | 63.87 |
| Revised clamps | Adjoining room | 2.118 | 15.12 | 13.74 | 72.12 |

Each run covered 30 stationary seconds. Shader time is the median of
five complete GPU timing intervals with one dispatch per frame. Both
runs reported zero pipeline waits. Both views showed bright windows.
The camera varied between loads and the adjoining room had substantially
more mesh work. Even the two original-shader window runs differed in
shader time (2.003 ms without an override versus 2.205 ms with one).
No speedup can be attributed to the change from these samples.

### LowSpec review and NoMesh recording

The review covered [LowSpec v1.2.0](https://github.com/sazory28/vodka-nomesh-lowspec/tree/2d5d3ef3cffaa5dc53755e0056a90c2be2131a45)
and the [original mesh change](https://github.com/sazory28/vodka-nomesh-lowspec/commit/595bddcf871a031eabcb18eff0236277ea45f32f).
Bittersweet already had preparation binding reuse, a 32 MiB texture
block policy for tight budgets and persistent decompression caching.
The new code reuses scoped argument barriers across internal ring splits,
narrows changed constant uploads in both compute and raster stages, and
reclaims contiguous copy heap space. It keeps the usual resolution,
lighting, texture detail and synchronization fallback. The
[F10 controls](GUIDE.md#nomesh-recording) default to the launch environment.

Native Linux tests exercise the recording decisions, including every
16-word change mask, a missing resource, history overflow and resets.
The allocator test compares small heaps against a per-slot occupancy
model. These tests do not execute the Windows command list or F10 UI.

#### Baseline checks on the RX 5700

Both runs used an existing guard-trimming executable, separate copies
of the same save, 1280×720 rendering at 1920×1080 output, 64×36 probes,
four storage workers, no frame generation and no runtime async compute.
The two switches below existed in that executable before this change.

| Existing switches | Spawn view | FPS | 1% low FPS | P99 ms | GPU busy |
| --- | --- | ---: | ---: | ---: | ---: |
| Both off | Bathroom | 20.32 | 17.79 | 55.59 | 97.5% |
| Root delta and scoped barriers | Kitchen | 19.93 | 18.46 | 53.61 | 97.6% |

Each stationary sample covered 30 seconds with zero recorded pipeline
waits. The different spawn views prevent an FPS comparison. Neither
run exercised the new code. A runtime build containing the changes
and a matched camera test are still needed to measure any benefit.

### NoMesh vertex reads

The unpack vertex shader reads attributes from the geometry produced by
the compute pass. When adjacent attributes share a record and scalar
type, the translator can split one attribute across two reads. For
example, four consecutive three-component vectors fit into three
four-word reads. The translator keeps the original layout whenever
repacking would save zero reads. It never fills gaps between attributes.

A native Linux replay of 20 mesh and pixel shader pairs from the bedroom
profile produced 20 vertex shaders that passed DXIL validation. Six
saved one raw buffer load each. The other 14 were byte-for-byte unchanged.
The static load count fell from 195 to 189 across the sample. A comparison
of all 384 output stores in the changed shaders found matching constants
and source byte offsets for in-range records. The counts give each shader
equal weight. They do not measure frame time. The gameplay samples above
used an earlier executable without this change.

#### RX 5700 vertex read experiment

The six changed pairs corresponded to five distinct vertex shaders in
a VKD3D capture. To isolate the change with the existing executable, the
test regrouped their SPIR-V word addresses according to the new DXIL
read masks. It retained the per-read address clamps and used SPIR-V
Tools to remove dead address calculations. All five modules passed
Vulkan 1.3 validation. The control used the original five captures
through the same VKD3D override mechanism. This experiment tests the
read layout independently of the runtime build.

Each trial used an isolated copy of the same bedroom save, a warm
pipeline cache, 1280×720 rendering, 1920×1080 output and a 64×36 grid.
Frame generation and async compute were off. The sample covers seconds
74 through 104 in the frame log. Detailed GPU timestamps add overhead.

| GPU timestamps enabled | View | FPS | 1% low | P99 ms | Mesh raster ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Packed | Window | 17.66 | 16.13 | 60.80 | 7.211 |
| Original | Adjoining room | 15.17 | 13.58 | 71.70 | 10.021 |
| Original | Window | 17.39 | 15.36 | 62.86 | 7.655 |

The window samples had roughly 370 mesh raster stretches per frame.
Their median raster times over five complete reporting intervals
differed by 0.444 ms. The adjoining room had over 500 stretches per
frame. The window comparison is one matched pair and cannot establish
a repeatable FPS gain. All three runs recorded zero pipeline waits
during sampling. The screenshots still showed bright windows.

| GPU timestamps disabled | View | FPS | 1% low | P99 ms | GPU busy |
| --- | --- | ---: | ---: | ---: | ---: |
| Packed | Window | 19.04 | 15.98 | 57.51 | 98.9% |
| Packed repeat | Window | 19.59 | 16.88 | 55.88 | 97.9% |
| Original | Adjoining room | 16.75 | 14.47 | 64.39 | 97.1% |
| Original repeat | Adjoining room | 16.87 | 13.09 | 63.33 | 98.3% |

The camera differed between variants in all four unprofiled runs.
These figures cannot establish a speedup. Pipeline waits stayed at zero
during sampling, while the host still reported eight dropped indirect
executions per frame. Both variants logged a suspend timeout after the
window closed. The story slots matched the original save after each
test. The 30 FPS target remains unmet.

#### Rechecking the window baseline without shader overrides

The next three RX 5700 runs used the existing guard-trimming executable,
the same starting save and the same resolution and grid. VKD3D shader
overrides and detailed GPU timestamps were off. Linux DRM counters for
the game process supplied graphics engine time. Engine counters can
overlap and their sampling boundaries differ from frame boundaries.

| RADV configuration | View | FPS | 1% low | P99 ms | Graphics ms/frame | GPU busy |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Default | Window | 18.94 | 15.25 | 57.29 | 49.66 | 97.5% |
| Compute and geometry wave32 | Window | 18.91 | 14.43 | 59.08 | 49.05 | 98.4% |
| Early NGG culling off | Adjoining room | 17.13 | 14.12 | 64.29 | 52.60 | 98.7% |

The first two runs sampled seconds 74 through 104. The process-only
`RADV_DEBUG=nonggc` trial used an isolated driver and pipeline cache
and sampled seconds 186 through 216. All three runs had zero shader
translation misses at startup. The default run loaded 2,681 pipelines
with saved blobs. The isolated trial made 2,233 without blobs and took
about 80 seconds to finish startup preparation versus about nine seconds
with the warm default cache. A shader cache hit can still require
driver pipeline compilation.

The earlier 23.32 FPS window result did not reproduce. Neither shader
overrides nor pipeline waits explain the entire gap. All three stationary
samples recorded zero pipeline waits. The two window views were similar,
and switching wave size did not recover the lost time. The culling trial
had a different view, so it cannot establish a performance gain. Keep
the normal RADV settings. The reason for the slowdown remains open.

### NoMesh triangle index checks

The compute shader receives a packed word containing three triangle
indices and a cull flag. For power-of-two vertex limits up to 512,
the translator tests all out-of-range bits and the flag with a single
mask. It preserves the configured interpretation of each field's edge
bit. Other limits retain individual unsigned comparisons. Indexed
output still extracts all three indices when writing the index buffer.

Native Linux tests compared both edge modes against individual checks
for all 1,024 field values in each position, with and without the cull
flag, plus 65,536 mixed words per mode and limit. In a replay of 20
profiled compute shaders, each had a limit of 128 and lost eight DXIL
instructions. Buffer store counts were unchanged. All 58 generated
variants passed DXIL validation in each edge mode, including depth-only
and packed depth variants where available.

To test the operation through the existing Proton executable, the
experiment replaced the corresponding comparison sequence in 622
captured compute modules. All passed SPIR-V validation for Vulkan 1.3
with scalar block layout. The control used the same override mechanism
with unmodified modules. Each sample covered seconds 74 through 104
at 1280×720 internal and 1920×1080 output, with grid 64, async compute
off, frame generation off and detailed GPU timestamps off.

| Index check | View | Modules loaded | FPS | 1% low | P99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Packed | Adjoining room | 612 | 16.79 | 14.63 | 63.48 |
| Original | Window | 622 | 19.40 | 16.50 | 56.74 |
| Packed repeat | Window | 612 | 19.04 | 16.26 | 58.10 |

The two window runs differed slightly in camera position and draw count.
The packed sample was 0.36 FPS slower. The static instruction reduction
did not yield a measured FPS gain. The module counts are distinct VKD3D
override log entries, which do not show how often a shader executed.
No sample recorded pipeline waits. Screenshots showed intact furniture
and character geometry in these views, with bright windows as before.
All three runs reported a suspend timeout after closing the window.
This comparison isolates the shader operation in the prebuilt executable.
A full build containing the translator change remains untested in gameplay.

### Investigating long gameplay pauses on Linux

Use `python3 tasks/stall_watch.py --pid "$game_pid" --gpu "$busy_path" > stalls.jsonl`
during play. Set `game_pid` to the process owning the visible Vodka window
and `busy_path` to the rendering GPU's `/sys/class/drm/cardN/device/gpu_busy_percent`.
Live collection needs xdotool and an X11 or XWayland window. For an existing
one-second title sample log, use `python3 tasks/stall_watch.py --csv samples.csv`.
Required columns are `time` (HH:MM:SS), `fps`, `ms`, `draws` and `gpu_pct`.
The per-frame benchmark CSV has a different format.

The watcher flags four consecutive samples with unchanged title statistics,
at least 100 draws and at most 5% GPU activity. These thresholds exclude
lightweight loading screens and can miss pauses during low-draw scenes.
A stationary scene can still trigger a false positive. The second JSON record
marks recovery, a sample gap or the end of observation. Times are approximate.
Use the frame CSV for frame times.

Live alerts include a histogram of thread wait channels. Closing records
sum process I/O bytes, major page faults and system-wide Linux pressure
counters in microseconds when available. System pressure includes other
processes. Correlate it with the runtime log before attributing a pause to
streaming, shader compilation or memory contention.

### Key Lento living room on the RX 5700

The December 19 comparison used the same prebuilt guard-trimming runtime
and isolated copies of one manual save. Walk from the balcony through the
sliding door, stop beside the couch facing the bedroom and let exposure
settle. Each sample covers 30 stationary seconds at 1280×720 upscaled to
1920×1080, Series S, grid 64, async compute off and frame generation off.

| Mesh path | Median reported draws/frame | FPS | 1% low FPS | P99 ms | GPU busy |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default | 8,831 | 15.70 | 13.60 | 68.45 | 98.6% |
| Primitive compaction | 8,299 | 15.92 | 13.65 | 68.19 | 98.3% |

The compaction camera faced farther right and included less of the kitchen.
The smaller draw count makes the small FPS difference inconclusive.
`VICTORY_MESH_EMU_COMPACT=1` increased the reported mesh pool from 262
to 324 MiB. Keep the default. Both runs recorded zero pipeline waits and
roughly eight dropped indirect executions per frame. The visible impact
of the dropped work remains unknown.

A separate run with `VICTORY_CARD_TIMES=1` averaged 14.24 FPS at a
median 8,729 reported draws/frame. Median GPU timings across complete
reporting intervals were 14.62 ms for mesh compute, 9.12 ms for mesh
rasterization and 1.81 ms for preparation. Gaps between command lists
accounted for 5.82 ms, including 4.13 ms behind copy-queue waits.
These timings include profiler overhead. Even eliminating all measured
gaps would leave the instrumented workload above 33.33 ms per frame.

### Removing repeated NoMesh cull writes

The mesh compute prologue initializes each primitive slot to the culled
value. The translator marks a first primitive export only if no primitive
export can reach it, including through a loop. When constant folding
proves that the marked store writes exactly the initial value, the
optimizer removes that store. It retains the prologue, later exports and
the indexed and fused paths.

Native Linux replay of 20 mesh shaders produced 58 variants including
available depth and packed layouts. Each lost one cull store and two
conditional branches in both corner-index modes. All original and changed
variants passed DXIL validation.

For a separate runtime experiment, VKD3D loaded captured SPIR-V through
the existing Proton executable. The modified modules omit the second
identical cull store at the same address. The control uses unmodified
modules through the same override path. This tests the store change in
isolation. It does not run a rebuilt translator or explicitly remove
the two DXIL branches.

| Living room, 30 seconds | Modules loaded | Median draws/frame | FPS | 1% low FPS | P99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original store | 622 | 8,924 | 15.75 | 13.67 | 68.23 |
| Repeated store removed | 612 | 8,867 | 15.82 | 14.81 | 67.23 |

Both samples had zero recorded pipeline waits. The cameras differed
slightly and the runtime reported seven dropped indirect executions
per frame in the control and eight in the modified run. The captures
showed similar furniture, geometry and lighting. One pair cannot establish
a performance gain or visual equivalence. Both runs logged a suspend
timeout on window close after sampling.

### Queue, geometry and allocation trials

These 30-second RX 5700 living-room samples used the same manual save,
1280×720 upscaled to 1920×1080, grid 64, async compute off and no
generated frames. Each trial changed one setting from its control.

| GPU timestamps | Trial | Median reported draws/frame | FPS | 1% low FPS | P99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| On | Normal queues | 8,729 | 14.24 | 11.84 | 76.33 |
| On | VKD3D single queue | 7,977 | 13.48 | 12.08 | 81.11 |
| Off | Default | 8,831 | 15.70 | 13.60 | 68.45 |
| Off | RADV legacy geometry | 8,933 | 15.22 | 13.38 | 70.03 |
| Off | Small shadow buffers pooled | 9,011 | 15.43 | 11.64 | 69.83 |

With `single_queue` added to `VKD3D_CONFIG`, median gaps behind copy
waits fell from 4.13 to 2.22 ms per frame, but total inter-list gaps
grew from 5.82 to 14.52 ms. Gaps within one submission accounted for
11.21 ms. This run faced farther toward the kitchen. The other cameras
also differed slightly. GPU timestamps add overhead, so compare only
within each group. The `RADV_DEBUG=nongg` test used a separate cache,
with monitoring reconnected before the indoor sample.

[Vodka Legacy 0.8.9](https://github.com/cgz12345/vodka-legacy/commit/c09d2123e1c74e3af3d5d45b5c0fbc6f723f5f81)
adopted a 7,500 MiB pooling threshold from lucabae's PR #169. Proton
reported 7,936 MiB here. Setting `VICTORY_SHADOW_SLABS=1` on the
existing runtime exercised the allocator that threshold would select.
The memory log recorded 413 MiB live in 432 MiB of pooled space.
Peak device use was 6.84 GiB versus 6.86 GiB by default. One 147.91 ms
frame had zero pipeline wait. The sample does not establish its cause.
Keep the 8,192 MiB default threshold and the existing opt-in on this
adapter. None of the trials reached 30 FPS.

### Experimental NoMesh vertex storage

A runtime built with this change accepts `VICTORY_MESH_VERTEX_PLANES=1`
at startup. Leave it unset for normal play. For records at least 16 words
wide, the compute shader writes four adjacent words per vertex across
the group before the next four words. The unpack shader uses the same
layout for vertex and triangle corner attributes. The last plane uses
only the remaining words. Buffer sizes, primitive records, vertex
precision and draw capacity stay the same. Position guards and explicit
output clearing retain the original layout.

The switch participates in shader cache identity. Never replace only one
stage of an existing pipeline. A mismatched reader would interpret the
wrong words as geometry.

On Linux, replaying 20 mesh and pixel shader pairs produced 98 variants
per setting. All passed DXIL validation. A separate check compared the
generated store addresses and selected input channels for group zero,
using triangle indices 1, 64 and 127 for unpacking. All 378,624 checks
matched the expected mapping. With position guards or clearing enabled,
each run produced byte-identical shaders across the two settings.

The RX 5700 RADV microbenchmark used two compute dispatches to write
256 groups of 128 vertices and read three corners per triangle. Each
trial alternated layouts for 160 pairs and discarded the first 40.
The table gives median combined GPU time in microseconds.

| Words per vertex | Original A | Planar A | Original B | Planar B |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 63.96 | 52.06 | 62.88 | 51.76 |
| 28 | 72.04 | 56.24 | 72.28 | 55.94 |
| 32 | 83.76 | 58.78 | 85.46 | 61.14 |
| 33 | 86.86 | 60.24 | 87.06 | 62.80 |
| 46 | 114.88 | 73.94 | 116.00 | 74.18 |

Writes accounted for most of the improvement. Reads alone slowed down
at 20, 28 and 33 words. Real exports can cross plane boundaries, raising
the store count from 216 to 264 across the 20 full mesh shaders. The
synthetic workload uses aligned writes and omits rasterization. In-game
frame times and image quality still need a paired living room test with
a runtime containing both shader changes.

#### Testing smaller vertex groups

With a runtime built from this revision, `VICTORY_MESH_VERTEX_PLANES=64`
splits the four-word planes of eligible 128-vertex groups into two
64-vertex blocks. Both shaders use the same addressing and keep the
original buffer capacity. This mode uses the layout from mode `1` for
other group sizes, records shorter than 24 words and records ending
in three words. The same position guard and clear restrictions apply.
Leave the variable unset for normal gameplay.

The RX 5700 test compared 64-vertex blocks against mode `1` using the
same synthetic workload as above. Four trials requested loop unrolling
and alternated which layout ran first. Each entry shows the reduction
in median combined write and read time across those trials.

| Words per vertex | GPU time reduction |
| ---: | ---: |
| 28 | 0.9–1.2% |
| 32 | 0.5–2.1% |
| 46 | 0.9–1.8% |
| 52 | 1.3–2.8% |
| 56 | 1.0–3.0% |

The 47-word case slowed down in three of four trials before excluding
three-word tails. Results for 42 and 44 words were mixed. The benchmark
omits rasterization and game shader arithmetic. Gameplay gains and
image quality still need testing with the updated runtime.

#### Combining writes within a vertex plane

Both experimental plane modes now combine adjacent writes from separate
mesh exports to the same lane's four-word block. The translator preserves
the channel order and skips gaps, overlapping writes and different
buffers. It keeps each group inside one basic block and stops at
intervening memory effects or wave operations.

Across 20 full mesh shaders, this reduced static raw buffer stores from
264 to 209 in the split layout. The normal layout used 216. The Linux
replay validated 98 DXIL variants in each of the three layouts. Each
plane mode passed 378,624 address checks and all 98 normal variants
matched the prior translator byte for byte.

A separate RX 5700 Vulkan test used synthetic values and the recorded
word order before and after combining exports. Three runs alternated
the two orders for 160 pairs per record size, discarding the first 40.
Median combined write and read time fell by 2.8–3.4% at 47 words and
0.5–1.0% at 33 words. At 28, 32 and 46 words the differences stayed
within 0.3%. These results measure the memory pattern in isolation.
The prebuilt game runtime lacks this change.

### Compute wave size in the Key Lento living room

The RX 5700 test used the existing Proton runtime, the game's own
1280×720 to 1920×1080 upscaler, Series S, grid 64, async compute off and
frame generation off. Each run loaded a copy of the same manual save
and followed the same route through the sliding door. The 30-second
samples started after exposure settled. The camera angles differ slightly.

| RADV_PERFTEST in the game process | Median draws/frame | FPS | 1% low FPS | P99 ms | GPU busy | Peak device usage |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `gpl` (setup default) | 9,031 | 15.61 | 14.18 | 69.21 | 98.45% | 6.83 GiB |
| `cswave32` | 9,021 | 15.66 | 13.89 | 68.28 | 98.71% | 6.82 GiB |

Keep the default. The difference is too small to establish a gain.
Both samples recorded zero pipeline waits and eight dropped indirect
executions per frame. The captures showed similar furniture, floor
detail, lighting and shadows. Both runs timed out during suspension on
window close. The manual slot passed checksum verification afterwards.

For experiments, apply process-specific RADV options **after** sourcing
the generated environment files. The AMD host plan sets `RADV_PERFTEST`
when sourced. The compute option requests a preferred wave size.
Individual shaders can still require a different size.

At the render phase checkpoint, both runs loaded 7,302 pipeline blobs
with zero translation misses. The runtime waited 3.56 seconds for 2,088
queued pipelines in the control and 56.74 seconds for 3,816 in the first
compute wave32 trial. These counts describe the queue at the start of
the wait. A blob hit still leaves driver work to do. The runs had
different queue depths and driver cache histories, so the delay cannot
be attributed to wave size alone.

### Pixel wave size at Key Lento

The RX 5700 ran the prebuilt Proton runtime at 1280×720 upscaled to
1920×1080 with grid 64, async compute off and no generated frames.
Three runs read identical copies of the same manual slot. The opening
exterior camera matched across runs. The following short samples cover
80 frame intervals starting ten frames after the first nonzero dropped
draw counter. All three samples recorded zero pipeline waits.

| RADV preference | Exterior FPS | Median ms | P95 ms | Render pipeline wait during loading |
| --- | ---: | ---: | ---: | ---: |
| Default A | 13.12 | 75.68 | 86.02 | 3.92 s |
| Pixel wave32 | 12.96 | 75.89 | 88.20 | 28.78 s |
| Default B | 13.05 | 75.15 | 87.62 | 3.47 s |

Keep the default. The short exterior samples show no gain from adding
`pswave32` to `RADV_PERFTEST`. Cache histories and queue depths varied.
An earlier wave32 attempt exited during loading after advancing the
account picker while pipelines were still preparing. The retry waited
for the startup cache checkpoint. The cause of the exit remains unknown.

The two 30-second kitchen controls averaged 17.25 and 17.14 FPS with
P99 frame times of 62.60 and 62.92 ms. The wave32 run spawned in the
bathroom with a black mirror and dark lighting. Its 29.87 FPS covers
about 2,100 reported draws per frame versus about 7,300 in the kitchen.
These indoor views cannot establish a wave size improvement. All three
sessions logged a suspend timeout on window close.

### Early command submission and cache space

The same RX 5700 exterior test compared the default queue depth limit
with `VICTORY_SEND_AS_PREPARED_MAX_INFLIGHT=0`. Zero allows the runtime
to consider early submission at any queue depth. Dependency checks still
apply. Both experimental runs submitted groups early, with no reported
ordering violations or unsent dependencies.

| Queue depth limit | Exterior FPS | Median ms | P95 ms |
| --- | ---: | ---: | ---: |
| Default A | 13.12 | 75.68 | 86.02 |
| Default B | 13.05 | 75.15 | 87.62 |
| Unlimited A | 13.06 | 74.40 | 94.90 |
| Unlimited B | 12.86 | 74.98 | 97.86 |

Keep the default. The median improved slightly but P95 frame times
increased in both trials. The experimental indoor samples showed
different views, so their FPS cannot be compared directly. A separate
attempt stayed on a black loading screen with one draw per frame.
It never split a submission. The cause remains unresolved.

If the log says `dstorage store: insufficient or unknown free space`,
existing decoded entries remain readable. The default reserve is 4 GiB
on the cache filesystem, plus a 4 MiB margin and space for the next
write. This is separate from shader and pipeline caches. In the second
successful trial, restoring free space from 1.6 to 4.8 GiB allowed
the DirectStorage index to grow by four records. Neither the loading
stall nor a frame rate change can be attributed to cache space from
these runs.

### PengVIn and NoMesh pixel reads

[PengVIn](https://radicle.network/nodes/iris.radicle.network/rad%3Az2K8fticzSEZb5PF9YDFk2GHY3V3b)
was reviewed at `bd66bedcb0c35edd55cee7e90a3a0a9e207dce47`.
Its 0.3.0 shader code selects compact mesh streams on GFX10.1 even
though the README lists RDNA2 through RDNA4. Its native Vulkan path
maps pixel reads back to mesh exports before assigning stream storage.
Bittersweet keeps its D3D12 buffer layout and existing Proton launcher.

With a runtime built from this revision, set
`VICTORY_MESH_PIXEL_READS=1` after sourcing the environment to try
the AMD NoMesh filter. Leave it unset for normal use. The unpack vertex
shader reads each ordinary attribute through the last component the
pixel shader needs. For example, an input that uses X and Z still
loads Y so Z keeps its original index. The shader fills trailing
unused components with zero. System values, half inputs and emulated
barycentric corner inputs retain their original handling.

Adding `VICTORY_MESH_PRUNE_OUTPUTS=1` also requests fewer compute
exports. That path requires a compatible resource interface and the
runtime DXIL validator. Verify activation in the log and the
`mesh_pruned_draws_total` counter. A failed check retains the original
compute shader. Prior runs of the prebuilt executable recorded zero
pruned draws. The new switch has no effect in that executable.

A native Linux replay used 150 mesh and pixel combinations and 60
mesh-only pipelines from a GPU timing capture. Both trials attempted
output pruning and retained the original shader when ineligible.
The filter changed 127 pixel-shaded pairs and no mesh-only pairs.
All 840 DXIL variants passed validation. All 210 vertex output
signatures matched across trials. The 420 components replaced with
constants were absent from the linked pixel read masks.

| Static DXIL counts across the replay | Off | On |
| --- | ---: | ---: |
| Vertex raw buffer loads | 1,403 | 1,326 |
| Vertex words requested | 4,637 | 4,217 |
| Compute raw buffer stores | 1,644 | 1,587 |

These totals count each pipeline once. Actual work varies with draw
frequency and how the driver lowers the instructions. Gameplay FPS,
lighting and geometry with the new translator remain unverified.

A second replay used 292 pipelines captured at the Key Lento balcony.
The filter changed 194 pairs. All 1,168 compute and vertex variants
passed DXIL validation. All vertex output signatures matched, and the
pixel read masks excluded all 678 components replaced with constants.
Static vertex raw buffer loads fell from 2,202 to 2,092 and compute
raw buffer stores fell from 2,562 to 2,480.

The RX 5700 capture used the earlier executable with GPU timing enabled,
Series S, 720p upscaled to 1080p, grid 64 and frame generation off.
Over 381 frame intervals it averaged 12.74 FPS with 97.4% GPU utilization
and no recorded pipeline waits. The existing compute pruning option
recorded zero pruned draws. The executable lacked the pixel read filter.
Keep both options off by default pending a same-scene gameplay comparison
with a runtime that includes the filter.

Other PengVIn techniques need separate measurements. Bittersweet
already has changed-only mesh constants. Its streaming allocator
would need new demand counters before trying PengVIn's reserve growth
policy. PengVIn's Vulkan command buffer allocation and Mesa patch
depend on its native backend and were excluded.

#### Rebuilt NoMesh gameplay comparison

A local Proton build of `0e3c02f` included the combined exports from
`798f51d`. It used `VICTORY_MESH_VERTEX_PLANES=64`,
`VICTORY_MESH_PIXEL_READS=1` and `VICTORY_MESH_PRUNE_OUTPUTS=1`.
The RX 5700 ran the same Key Lento save under RADV with Series S,
1280×720 upscaled to 1920×1080, grid 64, async compute off and frame
generation off. Each run used a private copy of the save.

| Scene and sample | Earlier build (FPS) | Rebuilt (FPS) |
| --- | ---: | ---: |
| Exterior, 80 intervals per warm run | 13.12 / 13.05 | 13.26 / 13.28 |
| Kitchen, 30 seconds per run | 17.25 / 17.14 | 17.66 / 17.69 |
| Kitchen, 1% low | 14.06 / 15.76 | 16.15 / 14.25 |

The warm exterior average improved by 1.4% and the kitchen by 2.8%.
The comparisons cover several changes together. The kitchen GPU was
98% busy, with peak device memory of 6.69 GiB across the two samples.
A different spawn in the bathroom averaged 30.10 FPS with a 23.38 FPS
1% low. Its much lower draw count makes it a poor predictor of outdoor
performance.

With a fresh translation cache and existing pipeline descriptions,
render preparation held the game for 234.8 seconds. Warm repeats took
4.35 and 4.34 seconds for this phase. The second repeat recorded 10,286
shader hits and zero misses through that checkpoint. The cold exterior
averaged 11.93 FPS including a 617 ms hitch. No pipeline wait was
recorded during that frame. Its cause remains open.

Generated shaders contained the 64-vertex layout. Compute output pruning
recorded zero active draws. The kitchen still reported eight dropped
indirect draws per frame at the median. Captures showed the character,
furniture and exterior geometry, with bright windows and dark interiors.
Keep these switches experimental pending isolated tests and a longer
route. All three exits logged a suspend timeout.

### Shader translation CPU cost

Change `621b4f2` processes a divergent branch region once when uniformity
analysis first rules it out. A native Linux replay of seven large shaders
in baseline, modified, modified, baseline order used 19.92, 18.21, 18.41
and 20.15 seconds of user CPU time. All seven DXIL outputs matched byte
for byte. The 8.6% CPU saving applies to this sample. The gameplay build
above predates this change, so its effect on startup and hitches remains
unmeasured.

### Testing GPU faults on cutscene exit

For a diagnostic run, set `VICTORY_SYNC_TEXTURE_VIEWS=1` after sourcing the
runtime environment. Leave it unset for normal operation. When a submission
needs to publish deferred texture views and previous flights are outstanding,
the submitter waits for the relay to finish them before updating the slots.
The wait runs at most once per submission, outside the texture registry locks.
Look for `texture views: drained flights before publication` in the runtime
log. The counter prints on the first drain and at powers of two.

The RX 5700 fault report showed an invalid GPU read in a range reused for
a 1024×1024 image. The address history alone cannot identify the reader.
Holding the displaced image until its fence completes protects its lifetime,
but an older list can still see a newly written descriptor. This experiment
tests that possibility for deferred views only. It may increase streaming
stalls. It leaves resolution, lighting, shader selection and save discovery
unchanged.

For comparison, keep the same executable, save, scene and graphics settings,
then repeat with the switch unset. Keep VKD3D-Proton fault reporting enabled
on both runs and save the runtime log, Proton stderr and kernel messages
separately for each attempt. One successful transition cannot establish
that an intermittent device loss is fixed.

### AMD shader settings under Proton

Profiling the pipeline workers on the RX 5700 traced repeated Wine
environment lookups to the BVH fence check in the instruction translator.
From `2877bec` onward, each lowering pass reads the BVH fence and integer
lowering settings once. The AMD defaults, explicit overrides and shader
cache key inputs are unchanged. Builds using source-based translation
keys can still require a one-time rebuild after source changes.

A GE-Proton 11-19 replay compared `9d3bd04` and `2877bec` on the same
two large shaders, in baseline, modified, modified, baseline order.

| Workers | Baseline seconds | Modified seconds |
| --- | ---: | ---: |
| One, sum of translation times | 2.87 / 2.80 | 2.35 / 2.32 |
| Six, wall time for six copies of the pair | 8.85 / 9.76 | 4.51 / 4.51 |

Every worker produced identical DXIL in all four trials. A separate
native Linux comparison matched seven larger shader outputs across
builds, with inconsistent timing under concurrent load. The six-worker
test repeats the same inputs to measure contention. Its 51.5% reduction
in elapsed time does not predict full startup time or gameplay FPS.

#### Warm startup and VKD3D-Proton fault reporting

For routine play on the RX 5700, leave `fault` out of `VKD3D_CONFIG`.
Keep other options unchanged. Enable it when collecting a GPU fault
report. The first launch after changing modes may need to populate a
different pipeline cache. Keep both directories if switching frequently.

With the isolated PengVIn RADV build, all 6,852 inspected fault-mode
blobs contained an empty Vulkan pipeline cache. All 6,806 inspected
normal-mode blobs contained driver data. A successful blob load alone
does not show whether RADV can skip compilation.

On the same RX 5700 and runtime binary, a warm launch with fault capture
took about 175 seconds from the first runtime log entry to render phase
completion. A warm run without it took 44.8 seconds and reached gameplay
using a copied save. The render waits were 120.7 and 7.0 seconds,
respectively. The runs began those waits with 5,932 and 3,150 pipelines
queued. Menu timing and workload differed, so these are observations,
not a controlled speedup ratio.

##### Earlier measurements

Two RX 5700 runs of `2877bec` used copies of the same save, GE-Proton
11-19, Series S, grid 64, 1280×720 upscaled to 1920×1080 and
`VICTORY_SYNC_TEXTURE_VIEWS=1`. Frame generation and async compute were
off. The only requested VKD3D configuration change was the `fault` flag.
Each configuration selected a distinct pipeline blob directory. Both
directories had previously compiled entries, with different coverage.

| VKD3D_CONFIG | Start to startup checkpoint | Render preparation wait | Shader hits / misses | Exterior FPS | Kitchen FPS | Kitchen 1% low |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `no_upload_hvv,fault` | 81.18 s | 45.72 s | 10,507 / 0 | 12.58 | 16.87 | 13.80 |
| `no_upload_hvv` | 11.31 s | 4.23 s | 10,511 / 40 | 12.73 | 16.71 | 14.77 |

Startup timing begins at the first runtime log entry. The game reports
the render preparation wait separately. Shader counts are cumulative
through render preparation. In a seven-second sample during the slower
startup, 13,272 of 13,838 pipeline worker samples were in RADV despite
the shader cache hits. Cache hits alone cannot establish startup speed.

The exterior samples cover 80 frame intervals each. The kitchen samples
cover 30 seconds each, with no pipeline waits and 6.33 GiB peak device
usage. The normal configuration had a 72.93 ms worst frame and 97.4%
GPU utilization. Both exits logged a suspend timeout. This single pair
supports keeping fault reporting for diagnosis. It shows no consistent
gameplay FPS advantage. Neither run reproduced the mission transition.

### RX 5700 shader comparison

These short Series S runs used the same default save, 720p internal
resolution, 1080p output, grid 64, no frame generation, and deferred
texture synchronization. The exterior sample covers 80 frames after
the first ten frames of the scene. Kitchen samples use seconds 72 to
95 of the frame log, the shared interval available for all four runs.

| Shader pack | Exterior FPS | Kitchen FPS | Kitchen 1% low | Kitchen P99 ms |
| --- | ---: | ---: | ---: | ---: |
| Existing pack, run 1 | 12.73 | 16.48 | 10.99 | 88.21 |
| Existing pack, run 2 | 12.40 | 16.61 | 14.46 | 65.81 |
| LowSpec four gather shaders | 12.47 | 16.51 | 14.98 | 66.00 |
| Gather plus composite and tile compute | 12.73 | 16.20 | 8.71 | 97.00 |

All 14 variants from [LowSpec 1.3.0](https://github.com/sazory28/vodka-nomesh-lowspec/commit/7f70ea5c9d32fb05abf90fb1df5ceb73c3862969)
passed DXIL validation. The two heap sizes were compiled separately.
Only the million-slot layout ran. The seventh shader changes adaptive
probe generation and was excluded from these comparisons. The six
replacements produced six shader cache misses at startup. Neither
test showed a repeatable advantage over the controls. No pipeline
waits were recorded in the kitchen samples. The replacements remain
outside the distribution.

A separate experiment grouped four mesh preparation records per
dispatch. A Vulkan comparison matched all 1,024 test records, but one
run crashed after the exterior scene. Another averaged 16.33 FPS over
30 seconds in the kitchen against 16.62 FPS with scalar preparation.
The runtime retains scalar preparation.

### Experimental Wine view lifetime check

Set `VICTORY_VIEW_AGE=1` in the launch environment to test the
[view creation fence check](architecture.md). It defaults to off and
does not change the pipeline cache identity. The RX 5700 test kept
`VICTORY_SYNC_TEXTURE_VIEWS=1` enabled in both builds and used the
existing shader pack. Through the render checkpoint the experimental
build reported 10,547 shader hits, zero misses and 8,291 cached pipelines.

Over seconds 72 to 102, the control averaged 16.62 FPS with a 13.46 FPS
1% low. View tracking averaged 16.33 FPS with a 9.48 FPS 1% low. Both
recorded zero pipeline waits. The exterior measured 12.40 and 12.34 FPS
respectively. A short run cannot establish whether the extra checks
prevent mission crashes. No GPU fault appeared in the test log, but
the title timed out suspending on exit. Test with a backed-up save and
check that saving and resuming work before relying on this mode.

### Graphics heap upload trials on the RX 5700

The feed can combine nearby uploads by copying the CPU-owned gap
between them. Both the maximum individual gap and the total bytes
bridged per flush limit this operation. All trials kept the GPU-owned
range exclusions, overlap checks, 256 KiB span limit and queue fences.

These single runs used the same Key Lento save with Series S, 720p
internal resolution, 1080p output, grid 64 and GPU timing enabled.
Kitchen FPS covers seconds 80 to 102. Queue waits use the complete GPU
reports within that interval, weighted by frame count. Copies are the
median per-frame counts from the final 20 heap reports. Exterior FPS
covers the same early 80-frame sample as the shader comparison.

| Gap in bytes | Budget | Exterior FPS | Kitchen FPS | Kitchen 1% low | Copies | Copy wait ms |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 512 | 1 MiB | 11.19 | 14.39 | 11.56 | 1,672 | 4.54 |
| 2,048 | 1 MiB | 11.47 | 14.93 | 13.57 | 858 | 4.10 |
| 4,096 | 1 MiB | 11.23 | 14.88 | 13.50 | 848 | 4.38 |
| 2,048 | 3 MiB | 11.70 | 14.79 | 13.23 | 209 | 3.92 |

No kitchen sample recorded pipeline waits. The 512-byte camera settled
slightly farther left. The larger budget reduced the copy count by
about 76% in the kitchen but saved only 0.19 ms behind copy queue
waits. The default recorded 11.73 ms of mesh compute and 9.79 ms of
mesh rasterization per frame. These phases warrant further profiling.

With GPU timestamps disabled, the 3 MiB trial reached 12.62 FPS
outside, then stopped at 75 seconds with a CPU access violation in
the game image. There was no corresponding kernel GPU fault. The
1 MiB control reached 12.84 FPS outside and completed the 30-second
kitchen sample at 16.60 FPS. This pair does not establish the cause
of the crash. Keep the 1 MiB budget and 2,048-byte gap.

### Monitoring stalls on native Wayland

With a benchmark CSV enabled, sample file progress and system pressure
without querying an X11 window. Supply the game PID and the busy counter
for the active GPU.

```bash
python3 tasks/stall_watch.py --pid "$pid" --frames /tmp/frames.csv \
  --gpu /sys/class/drm/card1/device/gpu_busy_percent > /tmp/activity.jsonl
```

The benchmark writer flushes at least once per second while presenting.
After three seconds without file growth, the monitor also samples thread
wait channels. Loading, pausing and losing focus can produce gaps too.
Use the frame CSV to measure actual intervals and correlate them with
the runtime log.

Two RX 5700 sessions using GE-Proton 11-19 with `PROTON_USE_WAYLAND=1`
exited normally after approximately 99 and 212 minutes. Excluding the
first 180 seconds of each run, 27 frame intervals lasted at least a
second. Nine included pipeline waits. The 13.67-second interval recorded
no pipeline wait and only 1.2 ms of submission preparation. The 7.64-second
interval recorded 7.60 seconds of preparation. The cause of both stalls
remains open. These samples include menus and transitions.

### Ordered NoMesh draws on native Wayland

The RX 5700 ran Series S at 1280×720 upscaled to 1920×1080, grid 64,
async compute and frame generation off, with synchronous texture views
and eager compute preparation. All three runs used copies of the same
save. The first frame with a nonzero dropped draw counter marked the
start of the motel scene. Samples cover seconds 1–7 at the motel and
20–50 beside the parked car. The last four columns describe the car
sample.

| Path | Motel FPS | Car FPS | 1% low FPS | P99 ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default unpack | 15.33 | 16.74 | 11.82 | 75.23 | 6.22 |
| Ordered indexing at 45a37c6 | 15.13 | 16.64 | 12.09 | 66.10 | 6.33 |
| Ordered with direct draws at 42eb5b9 | 14.91 | 16.67 | 13.60 | 65.58 | 6.32 |

The experimental runs used `VICTORY_MESH_EMU_INDEXED=ordered`,
`VICTORY_MESH_EMU_BATCH=1` and `VICTORY_MESH_EMU_COMPACT=0`. The revised
path avoided 628,401 indirect calls across 1,454,902 indexed draws
beside the car. GPU utilization averaged 98% in each car sample.
No measured interval recorded a pipeline wait. All three runs still
reported eight dropped indirect executions per frame in the car scene.
The ordered path increased the mesh pool from 262 to 324 MiB.

The captures showed comparable cars, characters, vegetation and shadows.
These were single runs with different cache histories. The revised motel
sample recorded 529 major page faults against four in the control.
The 1% low needs repeated measurements before drawing conclusions.
Keep the default unpack path. These samples do not establish cutscene
stability or resolve the longer pauses reported during play.

### Reusing vacant mesh slots

The RDNA1 NoMesh setup profile enables `VICTORY_MESH_FILL_BATCH=1`.
Other profiles keep the existing behavior. Set the variable to `0`
after loading the environment to restore the original flush policy.
The runtime can use a spare slot in a partially filled batch when
concurrent recording causes a collision. The 32-slot pool on the RX 5700
still occupied 262 MiB. This setting is independent of ordered indexing
and the F10 recording preference.

A profiling run with the original policy recorded 10.84 ms of mesh
rasterization, 8.95 ms of mesh compute and 1.30 ms of mesh preparation
per frame across 318 parked-car frames. Four complete GPU reports
covered those frames. The comparisons below omit GPU timestamps.

The same build of `1f3dab2` ran on native Wayland with Series S,
1280×720 upscaled to 1920×1080, grid 64, no frame generation, async
compute off and ordered indexing off. Each run used a copy of the
same save. The motel and parked-car intervals use the timing method
above. All sampled windows measured 1920×1080.

| Scene | Slot reuse | FPS | 1% low FPS | P99 ms | Worst ms | Peak local GiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Motel | Off | 15.36 | 7.93 | 126.05 | 126.05 | 6.02 |
| Motel | On, first run | 17.01 | 8.89 | 110.99 | 114.00 | 6.09 |
| Motel | On, repeat | 16.55 | 8.00 | 125.01 | 125.01 | 6.19 |
| Parked car | Off | 16.85 | 11.85 | 71.29 | 93.71 | 6.12 |
| Parked car | On, repeat | 18.37 | 13.32 | 59.00 | 102.87 | 6.18 |

The first optimized run spawned on the walkway, so its 18.66 FPS
walkway sample has no matching control. The matched car runs reported
median draw counts of 6,204 and 6,228 per frame. Slot reuse reassigned
1,409 draws per frame. Both runs reported eight dropped indirect
executions per frame and zero pipeline waits. The car scene improved
by 9.0% on average, but one frame still exceeded 100 ms. The control
also had more major page faults. These short runs do not establish
long-session stability or sustained 30 FPS.

### NoMesh ring capacity on 8 GiB GPUs

The RDNA1 NoMesh profile sets `VICTORY_MESH_RING_SLOTS=64` when the
host reports at least 7,936 MiB of VRAM. This allows for 256 MiB of
reserved memory on an 8 GiB card. The RX 5700 reported 8,176 MiB here.
Smaller cards and unknown capacities retain automatic sizing.

With slot reuse enabled, `VICTORY_MESH_RING_SLOTS=64` allows a larger
batch before a ring split. Set it to `32` to prefer the smaller ring.
Unset or unrecognized values keep automatic sizing. The runtime still
checks the pool against the memory allowance and tries smaller rings
if needed. Check the actual `ring` and `pool_mb` in the runtime log
after loading the world. This setting does not change shader identity.

In the frame CSV, divide the change in `mesh_batch_items_total` by the
change in `mesh_batches_total` over the same interval to get mean draws
per nonempty batch. Both counters measure recorded work. GPU completion
can lag behind recording.

One RX 5700 pair used the same executable, save, cache, scene windows
and graphics settings as the slot reuse trial. Each slot retained its
8 MiB output buffer and the same dispatch capacity. The 64-slot run
came first. The two runs used 524 and 262 MiB of mesh scratch space.

| Scene | Slots | Batches/frame | Draws/batch | FPS | 1% low FPS | P99 ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Motel | 32 | 195.99 | 26.04 | 16.70 | 6.49 | 154.14 | 6.15 |
| Motel | 64 | 117.39 | 43.45 | 17.22 | 8.57 | 113.87 | 6.36 |
| Parked car | 32 | 211.26 | 24.75 | 18.22 | 12.43 | 65.81 | 6.18 |
| Parked car | 64 | 138.94 | 37.76 | 18.93 | 13.78 | 59.20 | 6.33 |

The parked-car samples recorded 5,228 and 5,246 mesh draws per frame
at 32 and 64 slots respectively. Neither recorded pipeline waits.
The 32-slot sample also had 327 major page faults versus four at 64
slots. The 3.9% FPS difference needs replication. Longer streaming
tests are still needed to assess the extra 262 MiB. If memory pressure
causes stalls, use `VICTORY_MESH_RING_SLOTS=32` to compare the same scene
without changing resolution, draw capacity per slot or lighting.

### Correcting NoMesh compute output pruning

Before `4cf82cb`, a startup trace found 156 candidate shaders whose
resource bindings differed from the original pipeline. Another 237
had no unused channels. The split pipeline disallows promoted bindings,
but the pruned compute variants had used normal translation. Disabling
promotion for those variants let all 156 candidates pass startup checks.

A Linux replay covered 292 mesh and pixel combinations from Key Lento
with the 64-vertex layout and pixel read filter enabled. Of these, 220
allowed pruning. All 220 matched the original interface after the fix,
up from zero. The original and pruned compute shaders passed DXIL
validation. Static raw buffer store instructions across those pairs
fell from 2,272 to 2,147. Actual work depends on draw frequency.

The runtime includes shader cache source in its translation identity.
The first launch of the changed build recorded 5,233 startup shader
misses and 12,004 cumulative misses by the render checkpoint. The
next launch recorded zero and 39, respectively. At the latter checkpoint
it loaded 10,336 pipeline blobs and created four without a cached blob.
Keep the existing cache directory between runs.

### Legacy 0.8.10 rendering options

Based on [cgz12345/vodka-legacy v0.8.10](https://github.com/cgz12345/vodka-legacy/releases/tag/v0.8.10)
at `1302003b44fac401577b1c48031dca028a91a6cf`. The development tip
`3d6289895650a88d9d88827d4c1ee025b8b8a058` at review time added
documentation. Bittersweet uses its own setup and launch workflow.

Setup enables these switches on RDNA1 with NoMesh. For an existing
environment, set each variable after loading the environment and before
launch. Set either to `0` to compare against the earlier behavior.

- `VICTORY_AMBIENT_STABLE=1` limits an isolated bright sample and
  cushions a sudden drop in mean lighting. It checks frame numbers,
  camera motion and a 100 ms history window. A persistent light can
  reach full intensity on the next frame.
- `VICTORY_AMBIENT_TINTED_FILL=1` uses luminance to add missing light
  while retaining more of the original bounce color.

For missing geometry in large indirect draws, test one of the following
profiles at a time. Restart between tests. These modes leave the game's
resolution and texture settings alone.

| Environment setting | Eligible batched work | Preferred output allocation on an 8 GiB RDNA1 GPU |
| --- | --- | --- |
| No overrides | One original range | 64 × 8 MiB |
| `VICTORY_MESH_WIDE=2` | One dispatch covering four ranges | 8 × 32 MiB |
| `VICTORY_MESH_WIDE=1` | Two dispatches covering four ranges | 16 × 16 MiB |
| `VICTORY_MESH_INDIRECT_SPLIT=4` | Four original ranges | 64 × 8 MiB |
| `VICTORY_MESH_HALF_CHUNKS=1` | Up to eight half ranges | 64 × 8 MiB |

`VICTORY_MESH_INDIRECT_SPLIT=2` requests two ordinary ranges.
Value `0` keeps one range and `1` retains the full diagnostic sweep.
An explicit output size or group cap prevents wide allocation. Allocation
can fall back to smaller slots under memory pressure. The compact and
indexed paths use immediate dispatches for split work. Multi-record draws
and shaders that cannot safely rebase group IDs retain their original path.

`VICTORY_UNDERWATER_GUARD=1` clears the transmission tile mask and
bypasses the affected composite to preserve the existing HDR image.
This workaround can change underwater effects. It defaults on only for
Wave64-only devices in non-RT miss mode. Set it to `0` to disable it.
The RX 5700 supports Wave32 and keeps the original passes by default.

Frame generation waits now use a private fence event with a polling
fallback. This has no effect with frame generation off. Vendor-specific
Vega, Intel and NVIDIA workarounds and experimental local shadow isolation
were outside the RX 5700 port.

#### RX 5700 Wayland comparison

One warm run per mode on December 20, 2026 used identical save copies,
Series S, 1080p output, a 64×36 probe grid and both ambient filters.
Frame generation, async compute and indexed unpack were off. The motel
window covers seconds 1 to 7 after the dropped-draw counter first rose.
The parked-car window covers seconds 20 to 50. Both runs recorded zero
shader misses at the render checkpoint.

| Mesh pool | Motel FPS | Parked FPS | Parked 1% low | Parked P99 | Peak local usage while parked |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64 slots, 524 MiB | 17.51 | 18.91 | 12.92 | 62.53 ms | 6.31 GiB |
| Wide, 257 MiB | 13.75 | 14.37 | 2.16 | 95.02 ms | 6.22 GiB |

The wide run included a 1.93 s stall while parked. The 64-slot run had
a 2.44 s hitch at scene entry before the sample windows. Neither hitch
showed a pipeline wait. Parked mesh batches averaged 704 per frame with
wide dispatch and 137 with 64 slots. Both modes still reported eight
dropped draws per sampled frame. The comparison changes both coverage
and pool shape. It cannot isolate their individual costs or establish
a speedup over the previous runtime. Indoor lighting, underwater effects
and mission stability still need separate testing.

### Truck yard upload tests on the RX 5700

The December 21 Wayland trials used separate copies of one save, 1280×720
at 1920×1080 output, Series S, the 64-slot mesh pool, grid 64, and both
Legacy ambient filters. Frame generation, async compute and GPU fault
tracing were off. The 30-second stationary sample starts 14 seconds after
the first nonzero dropped-draw count. Traffic and shadows varied across
loads, including a trailer beside the parked car in the default run.

With GPU timestamps on, five complete reports per run covered the following
samples. The copy wait column measures gaps behind a copy queue wait.
The upload column measures the graphics scatter pass alone.

| Upload method | FPS | 1% low FPS | GPU frames | Copy wait ms | Upload ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default copy queue | 22.28 | 20.13 | 574 | 3.71 | n/a |
| Graphics scatter | 22.04 | 19.63 | 561 | 2.54 | 2.00 |
| Experimental vector scatter | 22.23 | 19.45 | 573 | 2.40 | 1.95 |

Both scatter trials set `VICTORY_HEAP_SCATTER=1` and
`VICTORY_HEAP_GAP=2048`. The experiment split aligned uploads into
1 KiB ranges and copied four words per lane with a scalar tail. The
shader matched a CPU reference for 4,096 synthetic ranges on RADV.
The reduction in queue gaps did not cover the extra graphics work.
Keep the default copy queue. The vector experiment was left out of
the runtime.

With GPU timestamps off, the normal path averaged 23.82 FPS (18.06 FPS
1% low, 49.98 ms P99). Setting only `VICTORY_MESH_ROOT_DELTA=1` gave
24.01 FPS (20.24 FPS 1% low, 47.72 ms P99). Median draw counts differed
by 118 per frame (4,554 versus 4,436), so the small FPS difference needs
replication. The sampled windows were 1920×1080 throughout. Both trials
averaged 97.5% GPU busy over 30 samples and reported zero pipeline wait
frames during the stationary interval. Both still reported about seven
dropped indirect executions per frame. This test does not establish
geometry completeness or sustained performance while driving.

### Texture recovery on cards with limited VRAM

Bittersweet uses the recovery timing from
[Vodka PR #3040](https://github.com/skuza-oss/vodka/pull/3040) and the
[LowSpec 1.4.0 integration](https://github.com/sazory28/vodka-nomesh-lowspec/commit/f36ee5c9100918a3d016486db09252be87bb2627).
After 150 eligible frames the runtime can restore one level of texture
detail. When the streaming pool is at least 90% full, recovery requires
a valid GPU budget sample showing room. Unresolved allocation failures
still block recovery. Neither the texture budget nor the pressure levels
that control mip selection have changed.

A quick reversal doubles the recovery interval, up to 1,200 frames.
Each 300 frames that a reduction holds removes one doubling. The Linux
test `cargo test -p victory-gpu --test pressure` simulates three reversals
and verifies recovery from level four in 2,250 eligible frames. It also
covers missing telemetry, new failures and repeated increases.

An RX 5700 test outside a shop at 1280×720 internal and 1920×1080 output
recorded 29.22 and 29.31 FPS in consecutive 30-second windows on the
previous build, and 29.40 and 29.32 FPS with the recovery change.
Both used the extra texture publication wait and a warm cache. Neither
run changed pressure level. These figures provide a stationary comparison
only. Streaming under sustained driving load still needs verification.
One earlier control attempt ended with an access violation before the
first measurement window completed.

### Cost of the deferred texture publication wait

The RX 5700 comparison below uses the same recovery build, 720p internal
resolution, 1080p Wayland output, grid 64 and the 64-slot mesh pool.
Frame generation, asynchronous compute, GPU fault tracing and DRED were
off. Each row covers 30 seconds starting 14 seconds after the first
nonzero dropped-draw counter. Each launch used a fresh copy of the scene's
save and the same warm cache.

| Scene | `VICTORY_SYNC_TEXTURE_VIEWS` | FPS | 1% low FPS | P99 ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop | 1 | 29.40 | 15.75 | 59.85 | 6.93 |
| Shop | 0 | 30.48 | 23.79 | 38.62 | 6.76 |
| Shop repeat | 0 | 30.67 | 25.56 | 37.94 | 6.77 |
| Truck yard | 1 | 30.82 | 23.25 | 38.17 | 6.78 |
| Truck yard | 0 | 31.15 | 24.47 | 39.12 | 6.79 |

The shop showed a repeatable gain with normal texture publication.
Traffic and mesh workload varied in the truck yard, where the difference
was smaller. The truck control lost external monitoring partway through,
but the in-game frame log covered the window. All runs recorded zero
pipeline wait frames and about seven dropped indirect executions per
frame. These stationary samples cannot establish geometry completeness,
cutscene stability or 30 FPS during driving. Keep the extra wait available
when investigating GPU faults.

### Tracking streamed mip levels

The runtime records one 16-bit completion mask per texture slice, following
[LowSpec 1.4.0](https://github.com/sazory28/vodka-nomesh-lowspec/commit/f36ee5c9100918a3d016486db09252be87bb2627).
Four slices fit inline. Larger arrays grow as pieces arrive. The format
reader currently accepts up to 16 levels. If that limit increases, widen
the mask before accepting the new layouts. A partial upload must still
cover every requested slice and level before a wider range can be used.

Run `cargo test -p victory-gpu --test mip_completion` on Linux to compare
the masks against a set of completed pairs. Tests cover duplicate and
out-of-order reads, partial arrays, one-slice volumes and out-of-range
pieces. A synthetic release-mode test on Linux inserted all but one
piece of an eight-level texture, checked for any completed level and
counted missing pieces. Median time per iteration over nine batches of
100,000 iterations was 155 ns with the tree and 19 ns with masks for one
slice. Six slices took 1,507 ns and 135 ns respectively. This measures
CPU bookkeeping only. It excludes detiling, GPU uploads and rendering.

### Optional LowSpec matrix shaders

Two compute shaders from [sazory28's LowSpec 1.4.0](https://github.com/sazory28/vodka-nomesh-lowspec/commit/f36ee5c9100918a3d016486db09252be87bb2627)
use shared memory to combine partial matrix products. The replacement
changes floating-point reduction order. It remains experimental.

After a normal Proton runtime build, run the following from the repository
root with Python 3.10 or newer and DXC on PATH or named by `DXC`.

```bash
python3 tasks/vodka-deps.py --matmul-pack
```

The helper verifies four source hashes, compiles the standard and wide
heap variants, and stages a separate copy of the shader pack. Only the
first preparation needs network access. After a runtime upgrade, move
`target/lowspec-matmul` aside and repeat the command. Use the normal
heap layout with this pack. Add this line after sourcing the environment
in the usual Bash launch block.

```bash
export VICTORY_SHADER_REPLACE="Z:$PWD/target/lowspec-matmul"
```

Run `unset VICTORY_SHADER_REPLACE` to return to the bundled shaders.
Keep the same prefix and cache. On the RX 5700 the first run missed
two shader cache entries and the next launch missed none.

At a construction site, GPU timestamps measured 0.119 ms per frame
combined for the original pair over 972 frames and 0.069 ms for the
replacements over 814 frames. The respective dispatch counts averaged
9.30 and 9.00 per frame. Each figure uses complete timing reports within
36 seconds after walking out of the shop's parking area. Traffic varied.
The measured savings apply only to those two shaders. The unprofiled
construction-site runs remained below 30 FPS.

The following 28-second windows begin one second after the same five-second
walk toward the site. The first replacement run used a pack beside the
binary. The repeat used the pack built by the helper. All three used
1280×720 internal resolution, 1920×1080 output, normal texture publication,
grid 64 and no frame generation. None recorded a pipeline wait.

| Pack | FPS | 1% low FPS | P99 ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: |
| Bundled | 27.50 | 21.35 | 41.78 | 7.11 |
| Matrix pair | 28.10 | 23.50 | 41.31 | 7.10 |
| Matrix pair repeat | 28.14 | 18.64 | 45.51 | 7.13 |

Draw counts varied from roughly 5,400 to 6,000 per frame. The difference
in average FPS cannot be attributed to the shader change alone.

### Adaptive indirect dispatch on RDNA1

Set `VICTORY_INDIRECT_ADAPTIVE_SPLIT=1` before launch to test the tile
bounds adapted from [Sazory's LowSpec 1.4.0](https://github.com/sazory28/vodka-nomesh-lowspec/commit/f36ee5c9100918a3d016486db09252be87bb2627).
Unset it or set it to zero to restore fixed dispatch counts. This runtime
switch leaves shader compilation and the six-record GPU clamp unchanged.

The renderer checks the shader, thread dimensions, descriptor layout,
texture extent and list capacity for final gather and projected decals.
It omits trailing calls only when the tile grid bounds the work. Unknown
layouts, conflicting metadata, shadow lists and water use the full count.
Look for `adaptive indirect split shortened a dispatch` in the log to
confirm activation. A decal resolve used one part on the RX 5700.

The same release binary ran the construction-site test above using the
matrix pair, warm caches and a fresh copy of the same save each time.
Each row covers 28 seconds with GPU timestamps disabled.

| Dispatch mode | FPS | 1% low FPS | P99 ms | Worst ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Fixed | 28.19 | 23.78 | 41.35 | 43.88 | 7.16 |
| Adaptive | 28.49 | 23.56 | 41.53 | 45.15 | 7.00 |

Both runs recorded zero pipeline waits. Traffic and parked vehicles
differed. The 0.30 FPS spread needs replication before changing defaults.
These short samples do not establish stability during long drives.

Separate upload experiments on this route retained the matrix pair.
Compute scatter with a 2048-byte gap averaged 27.20 FPS. A trial routing
the same disjoint ranges through graphics-list copies averaged 27.93 FPS.
With GPU timestamps enabled, graphics copies reduced the measured gap
behind copy waits from 4.64 to 3.16 ms per frame but occupied 2.01 ms
on the graphics list. The trial was removed. Direct mapped writes also
regressed the profiled run from 26.57 to 20.87 FPS. The normal batched
copy queue remains the default.

### Comparing mesh work and upload cost

Use `python3 tasks/frame_stats.py frames.csv START END` with elapsed
seconds for a single scene. The summary reports the percentage of native
frame intervals longer than 1/30 second. Lower is better. For complete
cumulative counters it also reports work recorded per frame and the
ratio of mesh items to batches. These counters measure submitted work
at recording time. They cannot tell whether all geometry was visible.

The following RX 5700 runs used the same construction-site timing window,
adaptive dispatch and the matrix pair. The scoped run enabled both
`VICTORY_MESH_ROOT_DELTA=1` and `VICTORY_MESH_SCOPED_BARRIERS=1`.
The direct run used `VICTORY_OBJECT_DIRECT=1` with normal mesh recording.

| Mode | Mesh items/frame | Prepare ms | FPS | 1% low | P99 ms | Over budget |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Normal | 4,751 | 4.44 | 28.49 | 23.56 | 41.53 | 80.05% |
| Scoped | 5,065 | 4.68 | 28.31 | 23.63 | 40.45 | 83.57% |
| Direct | 5,062 | 8.75 | 28.03 | 17.40 | 51.89 | 65.01% |
| Normal repeat | 4,788 | 4.28 | 28.32 | 22.03 | 41.00 | 81.06% |

Scoped recording issued 47.09 scoped barriers per frame. Direct writes
improved the share of frames meeting the budget but had worse slow frames.
All four samples recorded zero pipeline waits and roughly seven dropped
draws per frame. Traffic varied. Keep the default queued uploads.

An experimental 256 KiB direct-write limit reduced preparation to
4.47 ms but averaged 26.75 FPS with 5,282 mesh items per frame. At
1 MiB, the game stalled between submissions and later logged a null
write before the walk. No GPU reset appeared in the kernel log. The
normal repeat used that binary with direct writes off and completed the
walk. This single failure does not identify a cause. The size limit
was removed.

### Texture publication and submission on RDNA1

Use the normal submission order for play. Two tests with submission
ahead enabled crashed with access violations at different addresses.
One used four translation threads and crashed shortly after loading.
Another used six and failed during loading. Neither logged a kernel GPU
reset. The cause is unresolved. Both failures are excluded from the timing
table because they did not complete a sample.

To select the normal runtime behavior explicitly, set these variables
after sourcing the runtime and prefix environments in Bash. Use the
[usual launch command](../README.md#3-launch) with the same data and
cache directories.

```bash
export VICTORY_SYNC_TEXTURE_VIEWS=0
export VICTORY_SUBMIT_AHEAD=0
```

For a texture publication fault investigation, set
`VICTORY_SYNC_TEXTURE_VIEWS=1` to drain earlier GPU work before
updating waiting views. The experimental `VICTORY_SUBMIT_AHEAD=1`
moves detached lists, signals and waits onto a worker thread. The title
waits for queued work at presentation. Both switches are independent
of async compute.

The following measurements used a Radeon RX 5700 with 8 GiB VRAM,
Ryzen 5 5600, 16 GiB RAM, RADV 26.3.2 and Wayland. Each run loaded
a fresh copy of one save with a warm shader cache and sampled 60 seconds
in a stationary street scene. The window began 20 seconds after the first
nonzero dropped-draw count. The title upscaled 1280×720 to 1920×1080
with TAAU. All runs used six translation threads, grid 64, the 64-slot
mesh pool, no frame generation, no async compute and no DRED or VKD3D
fault tracing.

| Texture publication | Submit ahead | FPS | 1% low FPS | P99 ms | Peak local GiB |
| --- | --- | ---: | ---: | ---: | ---: |
| Extra wait | Off | 23.99 | 13.27 | 68.22 | 7.40 |
| Extra wait | Off | 23.79 | 13.43 | 70.08 | 7.49 |
| Normal | Off | 24.08 | 14.21 | 61.73 | 7.34 |
| Normal | Off | 24.67 | 15.41 | 59.23 | 7.34 |
| Extra wait | On | 23.20 | 12.71 | 71.13 | 7.57 |
| Normal | On | 24.60 | 15.16 | 59.64 | 7.35 |
| Normal | On | 24.65 | 15.29 | 60.04 | 7.34 |

A separate run with eight translation threads and submission ahead
averaged 23.61 FPS with a 15.01 FPS 1% low and 62.35 ms P99.
Traffic varied, and all samples recorded
some dropped indirect executions. These runs had no recorded pipeline
waits and cannot establish cold-cache performance, cutscene safety or
long-session stability.

Both controls and normal publication runs reported level 3 texture
pressure during gameplay. The existing streamer can thin distant textures
at this level. No texture, lighting or resolution setting changed between
samples. A separate GPU timing run with the extra wait measured 12.50 ms
between lists, including 6.24 ms behind a copy-queue wait. These intervals
can overlap CPU work and include profiling overhead.

### Heap upload batching on RDNA1

Set `VICTORY_HEAP_GAP_BUDGET_MB` to 1, 2, 3 or 4 before startup to
limit the total gap bytes copied per heap flush in MiB. Missing or invalid
values select 1 MiB. A higher limit can reduce the number of copy commands
at the cost of copying additional unchanged bytes. The per-gap limit,
256 KiB span cap and GPU-written range exclusions still apply. Changing
this setting leaves pipeline cache identity intact.

Four warm-cache RX 5700 runs used the same build, save and street camera
at 1280×720 reconstructed to 1920×1080 with frame generation off. Each
sample covered seconds 20 through 80 after the first recorded dropped
draw. The order was 4, 1, 1, 4 MiB. Values are means of two runs per limit.

| Gap budget | FPS | 1% low FPS | P99 frame time | Submission preparation | Peak local memory |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 MiB | 23.96 | 14.38 | 60.15 ms | 8.67 ms | 7.36 GiB |
| 4 MiB | 24.55 | 15.83 | 58.23 ms | 7.41 ms | 7.36 GiB |

Traffic varied. Dropped indirect executions averaged 8.84 and 10.34
per frame respectively. Both settings reached level 3 texture pressure
and neither recorded pipeline waits. The samples suggest a small gain
in this scene. They do not establish visual equivalence during movement,
long-session stability or a sustained 30 FPS.

### Diagnosing a frozen frame under Proton

The first stall report in each episode captures thread stacks. With
`VICTORY_LOG_FILE` set, look for the same path with `.stacks.log`
appended. For example, `runtime.log` gets `runtime.log.stacks.log`.
The fallback is `stacks.log` in `VICTORY_DATA_DIR`, then stderr.
The default delay is 20 seconds. Setting `VICTORY_STALL_S=0` disables
the observer. Very short delays can interrupt ordinary loading because
the observer briefly suspends each thread to read its stack.

Check the timestamp, process ID and final `end stack snapshot` line.
The DirectStorage section lists unsubmitted commands and closed state,
queued and running reads, pending statuses and staging usage. An unavailable
lock means the observer could not sample that state. A title streaming
request count alone does not establish that any worker is blocked.

With `tasks/stall_watch.py --frames`, each activity sample includes
process RSS, file-backed RSS, process swap and system available memory
in KiB, plus device-wide VRAM and GTT in bytes where available.
`system_pswpin_pages` and `system_pswpout_pages` measure system-wide
swap activity between samples. A process major fault can also reflect
file-backed I/O. It does not establish that the game was swapped out.

After a frame gap, the Linux monitor records thread
names, wait channels and cumulative CPU ticks after a three-second gap
and about every ten seconds thereafter. Compare names and times since
Linux thread IDs can differ from Wine IDs. A stationary GPU and sleeping
threads warrant checking submission, storage and fence waits together.

### Measuring the cost of GPU diagnostics

For routine Proton profiling, `VICTORY_D3D12_DRED=hw` requests device
removal diagnostics without inserting software markers for each draw.
Use `VICTORY_D3D12_DRED=1` to restore those markers when reproducing
a crash. VKD3D-Proton 3.2 logged stubbed breadcrumb and page fault
controls on the test machine, so hardware reports may be incomplete.
Stall stack logging is independent of this switch.

On an RX 5700 with patched RADV, Series S, 720p to 1080p TAAU and
frame generation off, two stationary warm-cache comparisons gave the
following results. Each pair used the same save and camera, with
synchronized texture views enabled. Keep the diagnostic mode constant
when comparing builds.

| Scene | DRED | FPS | 1% low FPS | P99 frame time | Mesh items/frame |
| --- | --- | ---: | ---: | ---: | ---: |
| House | 1 | 27.48 | 17.13 | 53.91 ms | 3185 |
| House | hw | 28.18 | 18.54 | 49.80 ms | 3101 |
| Street | 1 | 24.01 | 14.30 | 58.44 ms | 5715 |
| Street | hw | 25.59 | 17.32 | 54.48 ms | 5854 |

Traffic and visible mesh counts varied. These short samples measure
the combined effect of marker overhead and command recording changes
that become available when markers are off. They do not establish
sustained performance while driving.

#### Short descriptor table experiment

A follow-up street test compared the existing batched descriptor reader
with individual stripe checks for tables of one to four records. All
four runs used the lighter diagnostic setting above, 16 seconds of
settling and 48 seconds of sampling. The order was baseline, candidate,
candidate, baseline.

| Reader | FPS | 1% low FPS | P99 frame time | Mesh items/frame |
| --- | ---: | ---: | ---: | ---: |
| Batched | 25.59 | 17.32 | 54.48 ms | 5854 |
| Individual | 24.02 | 13.72 | 65.41 ms | 5894 |
| Individual | 24.87 | 16.54 | 54.47 ms | 6003 |
| Batched | 24.97 | 16.34 | 56.45 ms | 5858 |

For a secondary comparison, round mesh items per frame to the nearest
100, keep bins with at least 20 frames in every run and weight each
bin's mean frame time by its smallest sample count across runs.
Converting each weighted time to FPS gives 24.97 and 24.46 for the
baseline, 23.89 and 25.65 for the candidate. Mesh count alone cannot
control for material or pixel cost. The isolated read speedup did not
translate to a repeatable gameplay gain, so the batched reader remains.
No run recorded a pipeline wait. Command translation waits averaged
8.86–10.06 ms per frame across runs and may overlap other work.

### Command translation and list closing on the RX 5700

The Ryzen 5 5600 ran six translation workers on all twelve logical CPUs.
The street tests used the same copied save, patched RADV, Series S,
1280×720 to 1920×1080 TAAU, grid 64, the 64-slot pool and no frame
generation. Texture view synchronization was on. All trials requested
hardware diagnostics and the lock retry safeguard. None logged a
backoff event. Keep the title watchdog enabled.

With `VICTORY_THIN_TRACE_MS=2`, the runtime reports submissions taking
at least 2 ms. The frame CSV field `thin_wait_us` includes translating
lists on the submitting thread, sleeping and other submission work.
It cannot be treated as idle time or added to GPU waits to predict FPS.
`VICTORY_THIN_PRIORITY=always` keeps the workers above normal priority.
`normal-unthrottled` keeps them at normal priority with the same power
request. `VICTORY_ASYNC_CLOSE=1` queues list closing on a separate CPU
worker and joins before use. Async compute remained off.

| Translation priority | Background close | FPS | 1% low FPS | P99 ms | Mean submission wait ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Demand | Off | 24.73 | 13.53 | 66.31 | 6.97 |
| Demand | Off | 24.17 | 13.19 | 67.53 | 6.46 |
| Always above normal | Off | 25.10 | 14.97 | 62.42 | 13.01 |
| Normal unthrottled | Off | 24.67 | 11.40 | 83.41 | 19.27 |
| Demand | On | 25.09 | 14.43 | 62.98 | 13.86 |

The follow-up used the same setup with `VICTORY_THIN_TRACE_MS`
unset. It alternated two configurations in reverse order on the second
pair. Start a 48-second recording 16 seconds after gameplay begins.
Use the timestamps in the frame CSV for the actual interval because
writes are buffered. Reject runs that miss gameplay, stall or exit
with an error. Check native presents against frame counts.

| Priority and close | Seconds | FPS | 1% low FPS | P99 ms | Mesh items/frame | Dropped/frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Demand, inline | 50.10 | 25.17 | 13.59 | 68.01 | 5961 | 5.35 |
| Always above normal, background | 49.93 | 25.44 | 14.81 | 62.45 | 5764 | 10.46 |
| Always above normal, background | 50.93 | 25.41 | 15.23 | 62.15 | 5763 | 7.39 |
| Demand, inline | 50.01 | 25.16 | 14.41 | 62.50 | 5887 | 10.38 |

One additional control launch failed before gameplay with an access
violation while reading address `0x10`. The kernel log showed no GPU
reset. The last row is a fresh launch after that failure.

Both combined runs had fewer mesh items per frame. Applying the same
100-item bin weighting as the descriptor experiment across all four
samples gave 25.63 and 25.36 FPS for the controls, 25.16 and 25.18 for
the combined settings. Matching excludes rare workloads and cannot
account for different vehicles or materials. All four runs had zero
pipeline waits, with peak local usage between 6.96 and 7.01 GiB.
Dropped indirect executions persisted. The captures showed the same
road, character and vegetation with varying traffic.

Leave demand priority and inline closing at their defaults. The small
gain in raw averages did not hold at comparable mesh counts. These
samples do not validate stability on a driving route or in cutscenes.

### Measuring texture publication waits

With `VICTORY_BENCH_CSV` set and `VICTORY_BENCH_CPU=1`, the sibling
`.cpu.csv` file separates two reasons for draining earlier GPU work
with `VICTORY_SYNC_TEXTURE_VIEWS=1`.

- `texture_copy_wait` measures a drain requested before processing
  pending host texture copies.
- `texture_view_wait` measures a drain requested when a ready texture
  has waiting descriptor slots.

The first request consumes the submission's single wait. For each
phase, subtract the first cumulative `total_ns` from the last and
divide by one million and the number of native frames over the same
interval. Use `total_calls` deltas for drain counts. These waits are
already included in submission time. They do not measure the cost of
the descriptor write itself or predict the gain from removing a wait.

In a 50-second street sample with the settings above and translation
tracing off, the RX 5700 averaged 25.15 FPS. The 1,258-frame interval
covered by complete CPU reports showed 14.94 ms per frame in submission
waits. Of this, 14.91 ms came from 1.01 texture view drains per frame.
No pending copy triggered a drain.

An experimental check for stale and already published slots still
triggered 1.02 drains per frame and averaged 24.65 FPS. Matching mesh
counts as above gave 25.34 FPS for the control and 25.33 FPS with the
check. The check was removed. Earlier lists can index these descriptors
directly, so keeping a displaced texture alive alone would not make
overwriting the slot safe.

#### Waiting only for descriptor heap readers

A second experiment marked each list that bound a title descriptor
heap, including NoMesh draws. It checked every submitted list and
waited until the last potential reader had retired. It also waited
while the retirement thread owned a batch. The experiment kept the
full wait for pending texture copies and for async compute.

Four warm street runs alternated the experimental and regular policies
on one executable. The scene, reconstruction and camera matched the
texture publication test. Traffic varied. All runs completed without
a kernel GPU reset or a recorded pipeline wait.

| Wait policy | FPS | 1% low FPS | P99 ms | View wait ms/frame | Mesh items/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Heap readers | 25.44 | 14.28 | 63.59 | 14.94 | 5811 |
| Full | 25.59 | 14.39 | 64.10 | 14.51 | 5756 |
| Heap readers | 24.55 | 13.78 | 67.89 | 15.32 | 6106 |
| Full | 25.04 | 14.98 | 61.52 | 15.10 | 5776 |

Between checks 1,024 and 2,048 in each experimental run, only 13 and
12 checks respectively returned with other work queued. Matching
100-item mesh bins across all four samples gave means of 25.22 FPS
for heap readers and 25.09 FPS for the full wait. The full samples
favored the original policy, which remains in use. The experiment
was removed.

During the last two recordings, AMDGPU process counters from
`/proc/<pid>/fdinfo` showed graphics engine time of 80.09% and 79.14%
of elapsed wall time, respectively. Compute engine time was 11.85%
and 12.02%. These counters can overlap. They measure the application
client's engine activity and do not indicate shader occupancy.

### Dedicated transfers on the RX 5700

PengVIn's patched RADV can expose a transfer queue to VKD3D-Proton.
To test it for one launch, add this after sourcing the normal environment
in Bash. Use a subshell if you also use that terminal for other games.

```bash
export RADV_EXPERIMENTAL=transfer_queue
```

This replaces any other experimental driver options in that shell.
Use an empty value to compare with normal queues. Confirm actual use
by sampling the game's AMDGPU `drm-engine-dma` counter in
`/proc/PID/fdinfo` during gameplay. The driver advertising a transfer
queue alone does not prove it handled the copies.

Four warm launches used the same Proton build, executable and copied
street save on Navi 10. Each sample used the first 48 seconds after a
16-second settling period. The output was 1920×1080 with 1280×720 TAAU,
Series S, grid 64, 64 mesh slots, synchronized texture views, hardware
DRED and a 4 KiB heap gap. Frame generation and async compute were off.

| Queue order | FPS | 1% low FPS | P99 ms | Submission wait ms | Mesh items/frame | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Transfer | 26.20 | 14.50 | 62.88 | 13.52 | 5,899 | 7.08 |
| Normal | 24.96 | 14.19 | 66.03 | 15.48 | 5,927 | 7.09 |
| Normal | 24.91 | 15.14 | 61.57 | 14.58 | 5,983 | 7.06 |
| Transfer | 26.43 | 15.50 | 57.42 | 11.79 | 5,709 | 7.01 |

Traffic varied. Grouping frames by mesh item count rounded to the nearest
100, retaining groups with at least 20 samples per run and weighting each
by its smallest count across runs gave 26.07 FPS with transfers and
25.09 FPS normally. Process DMA activity rose from zero to about 11%.
All four runs exited cleanly with no pipeline waits or logged GPU resets.
Dropped draws remained between 6 and 11 per frame. These stationary
samples do not establish mission stability or sustained driving FPS.

A separate trial adding `single_queue` to `VKD3D_CONFIG` averaged
19.03 FPS with a 30.76 ms submission wait. Keep that option off.

### Geometry wave size with dedicated transfers

The same RX 5700 street test compared RADV's default geometry wave size
with `RADV_PERFTEST=gpl,gewave32`. Both used the transfer queue. The
geometry experiment used a separate pipeline and Mesa cache. The first
launch built the cache, so use the repeat for warm comparisons.

| Geometry | FPS | 1% low FPS | P99 ms | Mesh items/frame |
| --- | ---: | ---: | ---: | ---: |
| Default, first control | 26.20 | 14.50 | 62.88 | 5,899 |
| Default, second control | 26.43 | 15.50 | 57.42 | 5,709 |
| Wave32, initial launch | 26.86 | 15.89 | 56.57 | 5,675 |
| Wave32, repeat | 26.29 | 15.53 | 59.57 | 6,018 |

Matching mesh counts as above across the two controls and the warm
repeat gave 26.32, 25.65 and 26.87 FPS respectively. This suggests a
possible benefit under load, but one warm repeat cannot establish it.

Two additional runs enabled GPU timestamps. Eight complete intervals
per run covered 1,018 wave32 and 1,013 default frames. Wave32 averaged
4.97 ms in mesh rasterization and 3.80 ms in mesh compute, versus 4.73
and 3.63 ms by default. Wave32 also submitted about 3% more mesh items.
Keep the normal geometry wave size pending a repeatable improvement.

Gaps between lists averaged 9.45 ms with wave32 and 9.72 ms by default.
Of those totals, 4.72 and 4.51 ms respectively followed a copy queue wait.
The compute program identified as `CS_TAA2_Resolve` in the LumeGX review
(`639af729ff90d8241d82d04825c17ad79a7a0f98`,
`docs/oldwolf-v0.3.3-review.md`) measured 1.90 ms in both runs.
These measurements include timestamp overhead.

### Early copy submission with dedicated RADV transfers

The renderer normally sends at least 256 KiB of pending uploads to the
copy queue before CPU preparation continues. Smaller batches can merge
with later uploads. To compare schedules, set `VICTORY_EARLY_COPY_KIB`
to `64` or `1024`. Other values preserve 256 KiB. The switch leaves
the dependency waits and the final drain in place.

Each RX 5700 run loaded a fresh copy of the same street save. The
48-second sample began after 16 seconds of settling. All used the
transfer queue, a 4 KiB heap gap with a 4 MiB budget, synchronized
texture views, hardware DRED, grid 64 and Series S TAAU from 1280×720
to 1920×1080. Async compute and frame generation were off.

| Threshold KiB | FPS | Matched FPS | 1% low FPS | P99 ms | Mesh items/frame | Peak local GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 25.92 | 26.22 | 14.92 | 59.60 | 5,961 | 7.08 |
| 256 | 25.85 | 26.08 | 14.92 | 58.35 | 5,929 | 7.03 |
| 1024 | 26.38 | 26.27 | 14.57 | 61.73 | 5,805 | 7.06 |

Matching used the same mesh count groups as the transfer queue test.
Traffic differed across captures. All three runs exited with code zero,
logged a suspend timeout on window close and recorded no pipeline waits
during sampling. The kernel logs showed no GPU resets. Dropped draws
ranged from 5.2 to 10.4 per frame. The captures showed intact street
geometry, foliage, characters and vehicles. They cannot establish visual
parity in motion or indoors. The default had the lowest P99 frame time.
Repeat the comparison before adopting either small average FPS gain.

### Wine remapping and GPU readback trials

The [source comparison](PENGVIN_COMPARISON.md#december-24-source-review)
describes the two synchronization changes. The warm pipeline manifest
also ignores changes to DualSense selection, effect logging and early
copy thresholds. A different executable can still change the manifest.

The same stationary RX 5700 street protocol used 256 KiB early copy
submission, the transfer queue, 1280×720 TAAU to 1920×1080, Series S,
grid 64 and no frame generation. Each 48-second sample began after a
16-second settling period. The earlier control used the same copied save.
Traffic and parked vehicles varied.

| Build | FPS | Matched FPS | 1% low FPS | P99 ms | Worst ms | Frames over 100 ms | Peak local GiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Control | 25.85 | 25.78 | 14.92 | 58.35 | 74.60 | 0 | 7.03 |
| Both fixes | 25.89 | 26.18 | 13.88 | 63.21 | 113.48 | 1 | 7.10 |
| Both fixes, repeat | 26.07 | 26.30 | 11.75 | 61.66 | 171.64 | 3 | 7.07 |

Matched FPS uses the intersection of mesh count groups across these
three samples. The slowest frame in the repeat spent 139.41 ms waiting
during submission. No sampled frame waited for pipelines. Neither run
logged a GPU reset or a game exception. Both logged a suspend timeout
on close. Dropped draws averaged approximately ten per frame versus five
in the control. Street captures showed the character, road, vehicles
and foliage, but cannot establish mission or interior correctness.
The lower 1% lows warrant separate tests of each synchronization change
before updating an existing play installation.

A separate adaptive dispatch run reached 25.87 FPS and a 16.13 FPS
1% low. An experimental descriptor loop reduced synthetic CPU time but
showed no consistent gameplay improvement. One launch of that experiment
failed during loading with an access violation. The cause is unresolved.
The descriptor loop was removed before both synchronization runs above.

### Isolating Wine page reservation on Navi 10

Two more warm launches used the same executable and GPU readback
barriers as the synchronization trials above. Only
`VICTORY_WINE_RESERVED_PAGES=0` changed. Each row covers a 48-second
street interval after 16 seconds of settling. Both launches used
copies of the same save. The last column measures the submission
wait recorded on the slowest frame.

| Wine reservation | FPS | 1% low FPS | P99 ms | Frames over 100 ms | Worst ms | Wait on worst ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| On | 25.89 | 13.88 | 63.21 | 1 | 113.48 | 80.60 |
| On | 26.07 | 11.75 | 61.66 | 3 | 171.64 | 139.41 |
| Off | 25.75 | 14.12 | 65.17 | 0 | 90.17 | 0.00 |
| Off | 26.34 | 15.57 | 58.30 | 0 | 77.17 | 2.67 |

There were no pipeline waits. The off runs averaged 5,883 and 5,842
mesh items per frame versus 6,023 and 5,977 with reservation enabled.
Traffic changed between launches. These short, sequential trials cannot
establish that mapping caused the hitches. Keep the Wine remapping
safeguard while investigating the longer waits. On both off runs the
street captures showed the character, road, vehicles and foliage. Both
logged a suspend timeout on exit without a recorded game exception or
kernel GPU reset.

### Adaptive dispatch with dedicated transfers and Wine reservation

With reservation on, two further runs enabled
`VICTORY_INDIRECT_ADAPTIVE_SPLIT=1`. Both logs confirmed the shorter
decal resolve. The controls are the first two rows above.

| Dispatch | FPS | 1% low FPS | P99 ms | Worst ms | Mesh items/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Adaptive | 25.57 | 14.82 | 60.38 | 91.36 | 6,126 |
| Adaptive | 26.33 | 15.12 | 61.00 | 71.01 | 5,755 |

Matching 100-item bins with at least 20 frames in every run and weighting
by the smallest count per bin gave 26.24 and 26.52 FPS for fixed dispatch
and 26.87 and 25.62 FPS for adaptive. The 1% lows improved in both raw
samples, but the average gain at similar mesh counts did not repeat.
Keep adaptive dispatch optional.

Half-second samples during gameplay showed 88.1% and 89.9% mean GPU
utilization. Total device VRAM peaked at 7.43 and 7.44 GiB. Process RSS
peaked at 7.55 and 7.47 GiB with zero process swap reported. Both runs
had some system swap reads and no swap writes during sampling.
Both captures showed the character, road, traffic and trees. Neither run
logged a pipeline wait or GPU reset. Both logged a suspend timeout on
close. Around ten dropped indirect executions per frame remain unresolved.

### Diagnosing dropped indirect dispatches

Set `VICTORY_EARLY_RT_GUARD=1` to check single-stage compute dispatches
before refreshing the argument buffer, recording a clamp or binding the
pipeline. This applies only to walks through console structure memory
already rejected by the bind-time guard. Shaders using host structures
or heap structures take the normal path. The existing unbuilt-structure
policy still decides whether a walk is safe. The early check leaves the
non-RT lighting fallback and pipeline cache keys unchanged.

Compare `early_rt` with `indirect_count` in the runtime log. These are
interval totals. Workers can cross a reporting boundary, so also check
the cumulative dropped-draw count in the frame CSV. The early check
preserves the drop count. It saves preparation work for rejected calls.

On the RX 5700, all 78 reported intervals with early rejections matched.
The 19,668 rejections also matched the final CSV count over the entire
launch. This explains the dropped executions in this sample. It cannot
establish that every material or lighting pass rendered correctly.

The same release executable ran both 48-second street trials with
Wine page reservation on and adaptive dispatch off.

| Early guard | FPS | 1% low FPS | P99 ms | Mesh items/frame | Matched FPS |
| --- | ---: | ---: | ---: | ---: | ---: |
| On | 25.57 | 14.24 | 61.63 | 5,801 | 25.39 |
| Off | 25.10 | 15.37 | 57.52 | 5,897 | 25.45 |

Matching used the same 100-item method as above. The raw gain disappeared
at comparable mesh counts. Keep the early check off by default. Both
captures showed the character, road, cars and trees, with different
traffic. Both logged a suspend timeout on exit. Neither sample logged
a pipeline wait or kernel GPU reset.
