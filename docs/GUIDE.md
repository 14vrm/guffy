# Running Güffy on Linux

Start with the [build and launch instructions](../README.md). Run the
commands below in Bash from the repository root. They assume setup has
already written the two environment files.

## Patched RADV on RDNA1

Navi 10, 12 and 14 need a trusted x86-64 build of the
[PengVIn RADV patch](https://github.com/bit-twins/PengVIn-for-RDNA1/tree/0dd61cbbc2172b580312b50c551c752cc0206806).
It exposes the standard Vulkan barycentric feature to VKD3D-Proton.
Compute mesh emulation remains necessary. The following commands use
upstream's driver build tool once. Install its documented build dependencies
including Meson, Ninja, Python and the Mesa build dependencies first.

```bash
(
  set -e
  src="$(mktemp -d)"
  git clone https://github.com/bit-twins/PengVIn-for-RDNA1.git "$src/pengvin"
  cd "$src/pengvin"
  git checkout --detach 0dd61cbbc2172b580312b50c551c752cc0206806
  rustup toolchain install 1.100.1
  cargo build --locked --release -p pengvin -j2
  ./target/release/pengvin setup mesa
)
```

Run the regular [setup command](../README.md#2-set-up-proton-once) from
Güffy. Setup looks in
`$XDG_DATA_HOME/PengVIn/deps/mesa-inst/share/vulkan/icd.d/` (default
`~/.local/share/PengVIn/deps/mesa-inst/share/vulkan/icd.d/`). To import
another installation or replace an existing copy, pass
`--radv-icd /path/to/radeon_icd.x86_64.json`. Use a manifest and library
you trust. The installer checks the architecture and PengVIn entry point
names. SHA-256 checks detect subsequent changes and cannot authenticate
the original download.

For an existing installation with a customized `prefix.env`, preserve
it by updating just the host plan and driver from the repository root.
Replace the example manifest path with your installed file.

```bash
(
  set -e
  cargo build --locked --release -p guffy
  root="${GUFFY_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/guffy}/pengvin-radv"
  python3 tasks/install_radv.py /path/to/radeon_icd.x86_64.json "$root"
  mkdir -p "$root"/{mesa,vkd3d,dxvk-log,dxvk-state,victory}
  target/release/guffy plan --write .runtime
  source .runtime/guffy.env
  echo "$VK_DRIVER_FILES"
)
```

Back up any manual edits to `guffy.env` before regenerating it.
Start a fresh shell for the regular launch commands. Avoid overriding the
driver or cache paths in old benchmark scripts. The first launch uses
fresh caches. Deleting the entire Güffy cache also removes the
local driver copy. Reimport the manifest before launching again.
The PengVIn runtime, save profile and source checkout are unnecessary
after import. Keep Mesa's system library dependencies installed.

## Check your configuration

```bash
source .runtime/guffy.env
source .runtime/prefix.env
export SteamAppId=0 STEAM_COMPAT_APP_ID=0
export VICTORY_GAME_DIR='Z:\games\Title'
runtime="$PWD/target/x86_64-pc-windows-msvc/release/victory.exe"

cargo run --locked -p guffy -- doctor
"$PROTONPATH/proton" runinprefix "$runtime" config
```

Replace the example path with yours. The first command after the blank
line reports what Linux detects. The second prints the paths that the
Windows runtime sees. The diagnostic uses `runinprefix` so the output
reaches the terminal on GE-Proton. Launch the game with `run` as shown
in the README. Resolve missing game directories or policy warnings
before launching. The launch command in the README passes the executable
explicitly, so keep its path consistent with the configured game folder.

| Setting | Use | Default or example |
| --- | --- | --- |
| `VICTORY_GAME_DIR` | Original title files | `Z:\games\Title` |
| `VICTORY_DATA_DIR` | Saves and other persistent title data | `%LOCALAPPDATA%\victory\data` |
| `VICTORY_CACHE_DIR` | Rebuildable runtime caches | `%LOCALAPPDATA%\victory\cache` |
| `VICTORY_CONFIG` | Optional TOML configuration file | `victory.toml` in the working directory |

Use Linux paths for setup and Wine paths for the Windows runtime. Quote
paths containing spaces. Preserve the filename case used on disk.
To persist paths, copy [victory.example.toml](../victory.example.toml)
to `victory.toml` and edit the copy. Environment variables take
precedence over TOML. The shell still needs `VICTORY_GAME_DIR` if you
use it to construct the executable name as in the README.

## DualSense input and PlayStation prompts

With `Prompts = auto` in `bindings.ini` (the default), press a button, pull
a trigger or move a stick to switch the in-game symbols. DualSense and
DualShock use PlayStation symbols. Xbox and unidentified XInput controllers
use the original Xbox symbols. Keyboard and mouse input selects keycaps.
A button held on another pad does not continually reclaim the prompts.

If Steam Input exposes only a virtual Xbox controller, Güffy may have no
way to identify the underlying pad. To prefer the physical Sony pad over
a duplicate Xbox device under Proton, add these lines after sourcing the
environment files in the [launch instructions](../README.md#3-launch).

```bash
export VICTORY_DUALSENSE=native
export VICTORY_PROMPTS=playstation
```

Native mode gives the Sony controller priority while it reports input.
The fixed prompt style keeps PlayStation symbols visible even after a
keyboard press. Use `VICTORY_PROMPTS=auto` for mixed input. Restart after changing
a forced style. Automatic changes appear live on supported builds. If the
lookup hook is unavailable, symbols refresh when the game reloads the
prompt artwork. Animated prompts can retain the original icons.

The native HID reader supports rumble, adaptive triggers, light bar and
touchpad input over Bluetooth and USB. Leave `VICTORY_DS_TRIGGERS` unset
for automatic effects. Set `VICTORY_DS_TRIGGER_STRENGTH` to `weak`,
`medium`, `strong` or `off` to adjust resistance. Touchpad swipes send
D-pad presses by default. Set `VICTORY_DS_TOUCHPAD=map` to keep map pan
and pinch zoom without gameplay swipes.

Audio haptics require a four-channel DualSense USB audio endpoint visible
to Proton. Bluetooth rumble works independently. Check the runtime log for
`native PlayStation input` and the console for `PlayStation symbols: hook placed`.
If detection fails, check read and write access to the controller's
`/dev/hidraw` device and check for an input remapper hiding the pad.

## Protect your saves

The prefix is the directory passed to `--prefix`. Its `pfx` subdirectory
holds Wine's Windows filesystem. With the default Proton user, the data
folder is usually under
`$WINEPREFIX/drive_c/users/steamuser/AppData/Local/victory/data`.
Use the runtime's `config` output to confirm your actual location.

1. Exit the game and wait for Proton to finish.
2. Copy the entire data folder to a separate backup location. Keep older
   backups until you have loaded the new save successfully.
3. For experiments, point `VICTORY_DATA_DIR` at a working copy of that
   folder. Keep the backup untouched.

If the game asks you to choose another save, check the prefix, player
and data directory first. A different prefix can look like an empty
profile. Never delete the prefix as a shader troubleshooting step.

## Updates

Back up saves, then update a clean checkout and rebuild. If you installed
a particular Proton release, use its directory in place of `auto` to keep
that version. Use the same prefix as before.

```bash
git pull --ff-only
cargo xwin build --locked --release --target x86_64-pc-windows-msvc -p victory -j2
./setup.sh --proton auto --prefix "$HOME/.local/share/guffy/prefix" --no-sysctl
```

Repeat the [launch step](../README.md#3-launch) in a fresh shell. Setup
rewrites the generated environment files. Apply personal overrides after
sourcing them. Keep a separate record of any overrides you rely on.

## Pipeline preparation

A pipeline combines translated shaders with the graphics state needed
for a draw or dispatch. The runtime can reuse cached translations and
driver data across restarts, but it still creates pipeline objects.
A second progress bar during loading can cover work specific to the scene.

To prepare pipelines used by previous draws or dispatches, use the environment and variables
from [Check your configuration](#check-your-configuration).

```bash
"$PROTONPATH/proton" run "$runtime" \
  translate --pipelines --cache --early-only --jobs 1 \
  "$VICTORY_GAME_DIR\\shaders.rpf"
```

Omit `--early-only` if you have no prior play history or want a broader pass. One worker conserves memory but
can be slow. A new driver, translator build or shader setting can invalidate
cache entries. Some pipelines first appear during play.

## Radeon RX 5700

Keep the generated asynchronous compute setting off. An earlier test with
it enabled triggered a GPU reset. The RDNA1 profile uses a 64×36 diffuse
lighting grid. To compare 80×45, set `VICTORY_AMBIENT_PROBE_GRID=80`
after sourcing the environment. Neither grid guarantees a particular FPS.

The following optional overrides reproduce the memory settings used
on a 16 GB system with 8 GB of VRAM. Apply them before the launch command.

```bash
export VICTORY_TEXTURE_BUDGET_MB=2048
export VICTORY_COMMIT_RESERVE_MB=2048
```

The texture budget limits streaming work. Other allocations still use VRAM.
The commit reserve leaves headroom for memory allocations. Both values
differ in purpose from a cap on total process memory.

## NoMesh recording

In a runtime built with this feature, open **F10 → Picture → NoMesh
recording**. The setting applies to emulated mesh draws and is saved as
`mesh_recording` in the existing `[picture]` section of `settings.ini`.

| Choice | Effect |
| --- | --- |
| Default | Follow `VICTORY_MESH_ROOT_DELTA` and `VICTORY_MESH_SCOPED_BARRIERS`. Both are off when unset. |
| Off | Use standard binding updates and global barriers for indirect arguments. |
| Bindings | Skip unchanged bindings and upload just the changed span of root constants. |
| Scoped | Also restrict barriers to known argument buffers and reuse them across internal batch splits. |

Start with **Bindings**. Compare the same stationary view after loading.
**Scoped** is experimental. Return to **Off** if objects disappear or
flicker. None of these choices adjusts rendering resolution, texture
detail, lighting, frame generation or shader cache keys. Existing
prebuilt executables may lack the menu entry.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| The build cannot find DXC | Run `dxc --version` or set `DXC` to the full path of the Linux executable. |
| Setup cannot find Proton | Pass the directory containing the executable, then source both generated files again. |
| Unexpected GPU or fallback | Compare `doctor` with the runtime log's adapter and `automatic GPU compatibility profile`. |
| Menus advance without input | Run `unset VICTORY_KEYS` before starting. |
| Dark interiors | Check for `ready=true` and increasing ambient dispatch counts after loading. Some exposure defects remain. |
| A driver reset or crash | Stop the run. Record the driver, Proton version, last scene and error messages before changing settings. |

For a runtime log, set `VICTORY_LOG_FILE` to an absolute writable Wine
filename outside the checkout. For Proton logging set `PROTON_LOG=1`
and check `$PROTON_LOG_DIR`. When [reporting a problem](https://github.com/14vrm/guffy/issues),
include the output of `git rev-parse --short HEAD`, hardware, driver and
Proton versions, reproduction steps and relevant redacted log lines.
Keep game files, saves, caches and shader dumps private.
