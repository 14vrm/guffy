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
compute pipelines, VSync off for measurements and no frame generation.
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
twice per setting, then toggle VICTORY_ASYNC_COMPUTE and repeat. Use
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
