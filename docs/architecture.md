# Bittersweet architecture

Bittersweet builds two executables. The Linux CLI inspects the host and
prepares settings. The Windows runtime loads and executes the title under
Proton. Both come from this repository.

```text
Linux host                           Windows environment under Proton
setup.sh
  ├─ bittersweet doctor
  ├─ bittersweet plan
  └─ .runtime/*.env ───────────────► victory.exe run
                                      ├─ loader and console API translation
                                      ├─ file access and persistent storage
                                      └─ graphics and shader translation
                                           └─ D3D12 → VKD3D-Proton → Vulkan
```

## From setup to launch

1. [setup.sh](../setup.sh) checks tools and runs the
   [host CLI](../apps/bittersweet). The [host planner](../crates/bittersweet-host)
   reads Linux hardware information and chooses settings for memory,
   shader preparation and GPU compatibility.
2. Setup writes `.runtime/bittersweet.env` for the host plan and
   `.runtime/prefix.env` for Proton and Wine. The generated
   `.runtime/launch.sh` sources both files and executes a supplied command.
   The [README](../README.md) sources them directly so users can apply overrides.
3. Proton starts [victory.exe](../apps/victory). [victory-core](../crates/victory-core)
   resolves environment variables, TOML values and defaults in that order.
   [victory-loader](../crates/victory-loader) maps the title executable.
   [victory-hle](../crates/victory-hle) implements console APIs and routes
   supported calls to host services. [victory-game](../crates/victory-game)
   contains title-specific behavior.

## How the renderer chooses a path

The Linux planner chooses a profile from reported hardware. Proton and
VKD3D-Proton determine which device the runtime actually sees. On systems
with multiple GPUs, compare the host probe with the runtime adapter log.

[victory-gpu](../crates/victory-gpu/src/host.rs) queries the D3D12 mesh
shader tier and Shader Model 6.6 support. If either is unavailable or
the query fails, [victory-shader](../crates/victory-shader) translates
mesh work into compute and vertex shaders. The compute pass expands
geometry into reusable buffers. The vertex shader reads those buffers
for rasterization. The runtime checks barycentric support independently.

The log entry `automatic GPU compatibility profile` reports these decisions.
For diagnostics, `VICTORY_MESH_EMULATION=1` forces emulation even on a
capable device. Leave it unset for automatic detection. The shader cache
distinguishes translation modes.

## Storage and build inputs

| Data | Owner and lifetime |
| --- | --- |
| Title files | Supplied by the user outside the checkout |
| Saves | Persistent title storage under `VICTORY_DATA_DIR`. Back up before testing. |
| Runtime caches | Translations, pipeline records and converted data under `VICTORY_CACHE_DIR` |
| Driver caches | Separate paths in the generated Linux environment |
| Build dependencies | [tasks/vodka-deps.py](../tasks/vodka-deps.py) stages pinned inputs under `target` |

For exact revisions, rendering limitations and profiling methodology, see
[the Vodka integration notes](vodka.md). The [previous architecture](history/architecture.md)
and [early ray tracing research](history/fork-ray-tracing.md) are archived for comparison.
