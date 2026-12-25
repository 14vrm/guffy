# Güffy architecture

Güffy has a native Linux launcher, a host CLI and a Proton runtime. The Linux CLI inspects the host and
prepares settings. The Windows runtime loads and executes the title under
Proton. Both come from this repository.

```text
Linux host                           Windows environment under Proton
setup.sh
  ├─ guffy doctor
  ├─ guffy plan
  └─ .runtime/*.env ───────────────► victory.exe run
                                      ├─ loader and console API translation
                                      ├─ file access and persistent storage
                                      └─ graphics and shader translation
                                           └─ D3D12 → VKD3D-Proton → Vulkan
```

## Launcher and overlay

The [Dear ImGui launcher](../launcher/main.cpp) uses SDL2. It stores a
location pointer under `~/.config/guffy` and preferences in the selected
folder. [The session helper](../launcher/session.sh) receives positional
arguments, checks the title directory and runs setup in a child process.
A setup stamp ties the runtime to the package revision and installation
paths. The helper checks the host plan and Proton prefix before enabling
Play and checks them again on launch. It does not install system drivers.

The F10 settings panel uses Dear ImGui buttons, selectable rows and a
slider. It shares [the launcher palette](../launcher/theme.h). The
[CPU backend](../crates/victory-gpu/src/overlay/imgui.cpp) composites
the ImGui font atlas at every HUD scale and caches the resulting RGB
panels. It retains the D3D12 upload, HDR conversion and retirement paths.
The window thread forwards pointer events to the input poll. ImGui hit
tests use the same widgets as rendering. Mouse hover reads cached row
bounds so movement inside a row does not rerender the panel. The settings
model handles editing, cancellation and persistence for all input devices.

## From setup to launch

1. [setup.sh](../setup.sh) checks tools and runs the
   [host CLI](../apps/guffy). The [host planner](../crates/guffy-host)
   reads Linux hardware information and chooses settings for memory,
   shader preparation and GPU compatibility.
2. Setup writes `.runtime/guffy.env` for the host plan and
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

For AMD RDNA1, the host plan pins `VK_DRIVER_FILES` to a private
64-bit RADV manifest. Setup imports the driver and rewrites its library
path. The generated environment verifies both files and isolates Mesa,
VKD3D, DXVK and runtime caches under `pengvin-radv`. The D3D12 backend
continues to query mesh shaders and barycentrics separately. Loading this
ICD does not route D3D12 memory management through PengVIn's private ABI.
See the [comparison](PENGVIN_COMPARISON.md).

[Radeon generation detection](../crates/radeon.rs) is shared by the
Linux planner and DXGI adapter policy. Recognized RDNA2–4 devices use
system RADV and separate caches under `radv-<PCI device ID>`. The planner
requests local buffer objects on discrete cards and the partial HiZ
workaround on RDNA4. APUs keep the normal placement policy. Shader cache
profile matching still requires compatible translator settings and
capabilities. The glass prepass keeps its narrower list of tested IDs.

The Linux planner chooses a profile from reported hardware. Proton and
VKD3D-Proton determine which device the runtime actually sees. On systems
with multiple GPUs, compare the host probe with the runtime adapter log.

[victory-gpu](../crates/victory-gpu/src/host.rs) queries the D3D12 mesh
shader tier and Shader Model 6.6 support. If either is unavailable or
the query fails, [victory-shader](../crates/victory-shader) translates
mesh work into compute and vertex shaders. The compute pass expands
geometry into reusable buffers. The vertex shader reads those buffers
for rasterization. The runtime checks barycentric support independently.

The [optional AMD pixel read filter](vodka.md#pengvin-and-nomesh-pixel-reads)
uses the linked pixel shader's ISG1 read masks to limit attribute loads.
The same output plan controls compute pruning when requested. Buffer
offsets, signature rows and interpolation stay fixed. The filter switch
participates in the shader cache key.

The split NoMesh pipeline uses unpromoted resource bindings. The
optional pruned compute variant must disable binding promotion during
translation too. It has a separate cache key that includes the mesh
layout and linked pixel shader. The runtime still checks the resource
interface, output layout and DXIL before creating the replacement
pipeline. Any failure leaves the original compute shader in place.

The log entry `automatic GPU compatibility profile` reports these decisions.
For diagnostics, `VICTORY_MESH_EMULATION=1` forces emulation even on a
capable device. Leave it unset for automatic detection. The shader cache
distinguishes translation modes.

The [NoMesh recording preference](GUIDE.md#nomesh-recording) passes from
the existing settings table through the F10 handler to the GPU command
recorder. It only affects the emulated path. A batch can split internally
when the slot ring fills. The recorder can carry the argument buffer
history across that split because the queued stages must pass
`mesh_batch_safe`. A normal flush consumes the history and a command list
reset clears it. An unknown buffer or a ninth distinct buffer triggers a
global barrier. No pointer from the history is dereferenced.

Concurrent command lists advance one shared slot counter. A list can
receive the same slot twice before its deferred batch fills. With
`VICTORY_MESH_FILL_BATCH=1`, the recorder first checks for a vacant
slot in that batch's allocated ring. It chooses the slot before binding
any buffer address. The normal transition masks track the final choice.
A full ring or the configured batch limit still forces a flush. Draw
order, resource sizes, synchronization rules and shader identity stay
unchanged. The frame CSV counts reassigned draws in
`mesh_slot_reused_total`. Multiple reassignments can happen within a
single batch, so the count does not measure eliminated flushes.

The [bounded dispatch planner](vodka.md#legacy-0810-rendering-options)
splits eligible single-record indirect work into consecutive ranges. The
PREP_FAST kernel subtracts the starting group from the indirect count.
The compute shader receives the same offset for the original group ID.
Only this map-free path can combine ranges into wider allocations. The
ordinary group limit still applies to direct draws and mapped dispatches.
The ambient build compiles separate KEEP and RAISE variants for Wine,
sharing unaffected passes across lighting settings.

The experimental ordered NoMesh path builds an index buffer in primitive
order so adjacent triangles can reuse vertices. Wine requires explicit
selection, batching enabled and legacy compaction disabled. The indexed
vertex shader accepts only vertex and constant outputs. Other shaders
retain the original unpack path. Both compaction and ordered indexing
require the argument preparation pipeline for indirect draws. If that
pipeline cannot be created, neither consumer is enabled. Each batch
still checks the index buffer capacity before selecting the indexed path.

Ordered indexing keeps three indices per primitive, including three
zeroes for culled triangles. For direct work the CPU knows the exact
index count and calls `DrawIndexedInstanced` without writing or reading
an indirect draw header. Indirect work still uses the GPU count.
The frame log includes direct ordered draws in both
`mesh_indexed_direct_total` and the aggregate `mesh_indexed_draws_total`.
Legacy compaction emits a variable number of indices and always needs
the GPU count.

The copy heap allocator tracks freed ranges separately from its unused
suffix. If neither alone fits, a freed range ending at the suffix can
extend into it. Any placement touching retired memory still requires
a GPU clear. A caller without a clear source can only use fresh memory.

With `VICTORY_VIEW_AGE=1`, each hosted texture tracks the first creation
of each resolved shader view. A recording thread previews new views in
a private CPU descriptor heap outside the texture registry lock. Before
publishing a slot, the registry checks the current resource and mip range
against the completed submission number. Unknown or busy entries stay
in the existing hold queue for retry. The history dies with the resource.
This check operates independently of the optional deferred update drain.

## CPU work and temporary storage

Each submitting thread can reuse three empty vectors for translated lists,
recording slots and pending work. Nested submissions take independent storage.
The output stays with the caller until the batch drops. No recording references
survive in the cache. Each vector retains at most 256 slots.

On a DirectStorage miss that populates both decoded caches, the disk writer
shares the immutable zlib buffer with the RAM cache after the destination
write succeeds. The writer reserves the full allocation capacity until it
releases its reference, even if RAM eviction happens first. Other payloads
still use the bounded copy path.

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
