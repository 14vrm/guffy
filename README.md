<img src="launcher/guffy.png" width="96" alt="Güffy icon">

# Güffy

Güffy is an experimental Linux compatibility layer for Xbox Series X|S
software. Its Vodka-based runtime translates console graphics to Direct3D 12.
Proton and VKD3D-Proton run that workload on Vulkan. Güffy handles
hardware detection, setup and configuration.

**What works today?** On a Radeon RX 5700, testing reached the end of the
first mission and loaded a save inside the Key Lento house. Interior lighting,
reflections, save reliability and frame pacing still have known issues.
[Check the tested hardware and limitations](docs/STATUS.md) before installing.

**Radeon support** — RDNA1 requires the private patched driver. Supported
RDNA2, RDNA3 and RDNA4 adapters use system RADV. After changing cards,
run setup again if prompted. The new adapter gets its own shader cache.
The newer profiles have [automated coverage](docs/STATUS.md#radeon-profile-coverage)
and still need gameplay testing on those GPUs.

## Open the Linux launcher

Download the [AppImage](https://github.com/14vrm/guffy/releases/latest/download/Guffy-x86_64.AppImage)
or follow the [Flatpak instructions](#flatpak). The
[release page](https://github.com/14vrm/guffy/releases/latest) includes
SHA-256 checksums for both downloads. See [Before you start](#before-you-start)
for the tools needed to build the Proton runtime during first setup.

```bash
chmod +x Guffy-x86_64.AppImage
./Guffy-x86_64.AppImage
```

If FUSE is unavailable, run `./Guffy-x86_64.AppImage --appimage-extract-and-run`.
The UI opens without a Rust toolchain. The Linux release includes the
runtime source. Its first setup builds the Proton runtime locally and needs
the tools listed below, including Linux DXC. A locally packaged release
with the runtime included skips that build.

1. Open **Game files** and select the directory containing both title files.
   Enter a Linux path or use **Browse** with Zenity installed.
2. Keep `~/.guffy` or choose a dedicated writable launcher directory.
   The location pointer stays at `~/.config/guffy/location`. Switching
   folders selects a separate installation and leaves existing data in place.
3. For existing saves, choose **Local saves** and select the data root
   containing the title ID directory. Leaving it blank uses the new
   prefix. Check this choice before starting a new game.
4. Select **Save changes**. Choose **Set up** for a fresh prefix, or
   **Update runtime** for a source build update. **Patch RADV** appears only
   when a required driver is missing, damaged or differs from its source.
   Bundled runtime updates install on **Play**. On RDNA1 the launcher
   imports a trusted patched ICD or builds PengVIn Mesa locally using the
   [Mesa prerequisites](docs/GUIDE.md#patched-radv-on-rdna1).
   The system driver stays intact. Other GPUs skip the driver step.
   Supply an installed Proton folder or leave it blank for verified GE-Proton.
5. After verification, choose **Play**. Open **View log** for setup or launch
   errors. The launcher log is replaced on the next setup or launch.
   For shader preparation diagnostics, compare `runtime.log` with
   `runtime.previous.log` in the selected launcher folder. A custom
   `VICTORY_LOG_FILE` keeps its own location and bypasses rotation.
   Keep the same launcher folder between sessions to reuse the shader cache.
   A new folder starts cold. Driver or shader translator changes may require
   rebuilding some pipelines even when your saves are unchanged.


### Flatpak

Download the [Flatpak](https://github.com/14vrm/guffy/releases/latest/download/Guffy-x86_64.flatpak). Install
the bundle in your software center or run these commands with Flathub
configured for GNOME Platform 51.

```bash
flatpak install --user ./Guffy-x86_64.flatpak
flatpak run io.github._14vrm.Guffy
```

Both packages share the launcher directory, settings and selected saves.
Use one at a time. The Flatpak exports the Güffy icon to the desktop menu.
For AppImage, use your desktop's AppImage integration to register the
embedded desktop entry and icon.

The Flatpak UI can read and write host files. It runs
the folder picker, setup and Proton on the host through `flatpak-spawn`.
This grants host command access. Only install a build you trust.
The same host tools are required for first setup in either package.

### Console graphics and individual settings

Under **Graphics**, choose the **console profile** that the game sees.
Series S remains the default. Series X may require more memory.
Separately, the optional **graphics preset** sets 54 shared quality values.
**Series S**, **Series X**, **PS5**, **PS5 Pro**, **Low-end** and **Max quality**
follow the columns of [the preset table](launcher/presets.txt). Series X
and PS5 match on these fields. PS5 presets only adjust image quality.
Low-end and Max quality are experimental Güffy profiles. Max quality can
exceed 8 GB of VRAM. Presets preserve ray tracing controls, resolution,
frame generation and upscaling.

**Advanced** lets you search by name. Hold a label for help. **Overrides only**
shows non-default values. Choose **Game default** to clear one value.
**Clear overrides** resets the Advanced page. Review before saving.

The launcher reads the title's `settings.ini` when you open settings. Save
changes to update individual fields in the same file as F10. Selecting a
preset fills in its values once. Later in-game changes persist and can
turn the preset into **Custom**. Explicit environment variables still take
priority. Resolution, V-sync and console selection remain launch options.
The save data folder determines which settings file you see.

### In-game controls

Button prompts follow the last controller you use. With automatic prompts
enabled, press a button to switch between PlayStation and Xbox symbols.
See [controller detection and manual overrides](docs/GUIDE.md#dualsense-input-and-playstation-prompts).

Press **F10** to open the Dear ImGui settings menu. On a touchscreen,
tap the top-right corner. Touch requires pointer events or touch-tagged
mouse events under Proton.

- **Mouse** — Hover to highlight a row. Scroll to browse. Click a setting
  to edit it, then turn the wheel to change the value. Click the same row
  again or choose **Confirm** to save. Right-click to cancel or go back.
  Drag the first-person field of view slider and release to save.
- **Touch** — Tap a category or setting. Use **Up** and **Down** to browse,
  **Previous** and **Next** to change a value, then **Confirm** or **Back**.
- **Keyboard and controller** — Use arrows or the D-pad to navigate,
  Enter or A to select, and Esc or B to cancel. **F9** toggles performance
  statistics.

### Build the launcher locally

To build both formats, install Flatpak and run
`GUFFY_FLATPAK=1 bash launcher/package.sh`. Both files land in `target/`.


Install a C++17 compiler, SDL2 and libpng development headers, pkg-config,
curl, util-linux, ImageMagick, desktop-file-utils, squashfs-tools and DejaVu Sans or Adwaita Sans. The build
checks the Dear ImGui and AppImage runtime downloads against pinned hashes.

```bash
bash launcher/package.sh
./target/Guffy-x86_64.AppImage
```

To include a previously built Proton runtime, pass its release directory
to `launcher/package.sh`. It must contain `victory.exe` and the matching
`shader-replace` directory. A standard in-tree Cargo build stores the
latter at `target/shader-replace`. Keep game files out of the package.

## Before you start

- Use x86-64 Linux with a working Vulkan driver and a case-sensitive filesystem.
  The tested setup used Mesa RADV and GE-Proton11-19.
- Supply legally obtained title files in a directory **outside the checkout**.
  The examples use a folder containing `game_scarlett_master.exe` and
  `shaders.rpf`. Compatibility with other titles is unverified.
- Install Bash, Git, Python 3, curl, jq, tar, sha512sum, [rustup](https://rustup.rs/),
  Clang/LLVM and LLD. Install the Linux x86-64 build of
  [DirectX Shader Compiler](https://github.com/microsoft/DirectXShaderCompiler/releases).
  Put `dxc` on your PATH or set `DXC` to its absolute filename.
- Allow space for the build, Proton prefix and growing shader caches.
  The first build downloads pinned dependencies from GitHub. You do not
  need a separate Vodka installation.

## 1. Build

Run the following in Bash. Keep the repository root as your working directory
for the remaining steps. Rustup reads the toolchain and target from
[rust-toolchain.toml](rust-toolchain.toml).

```bash
git clone https://github.com/14vrm/guffy.git
cd guffy
cargo install --locked cargo-xwin
cargo xwin build --locked --release --target x86_64-pc-windows-msvc -p victory -j2
```

The executable is named `victory.exe`. A native Linux build of the
`guffy` command provides host diagnostics only.

## 2. Set up Proton once

**RDNA1 requires [PengVIn's patched RADV](docs/GUIDE.md#patched-radv-on-rdna1).**
Build it before setup. Setup detects the default installation or accepts
`--radv-icd /absolute/path/to/radeon_icd.x86_64.json`. It installs a
private copy and checks it before launch. System Mesa remains unchanged.
Existing RDNA1 installations must regenerate the host plan as described
in the guide. Other GPU families keep their normal Vulkan configuration.

For a new installation, this downloads GE-Proton, verifies its checksum
and initializes a Wine prefix outside the repository. The prefix holds
the Windows environment, including the default save directory.

```bash
./setup.sh --proton auto --prefix "$HOME/.local/share/guffy/prefix" \
  --init-prefix --no-sysctl
```

To use an installed Proton version, replace `auto` with the absolute path
to the directory containing its `proton` executable. Automatic downloads
may select a different version from the one tested. For an existing
installation, reuse the original prefix path and omit `--init-prefix`.
[See the guide for updates and save backups](docs/GUIDE.md).

## 3. Launch

Run this block in each new shell from the repository root. Replace
`Z:\games\Title` with the Wine path to your game folder. By default,
Wine maps Linux `/games/Title` to `Z:\games\Title`.

```bash
source .runtime/guffy.env
source .runtime/prefix.env
export VICTORY_GAME_DIR='Z:\games\Title'
export SteamAppId=0 STEAM_COMPAT_APP_ID=0
unset VICTORY_KEYS

runtime="$PWD/target/x86_64-pc-windows-msvc/release/victory.exe"
"$PROTONPATH/proton" run "$runtime" run \
  "$VICTORY_GAME_DIR\\game_scarlett_master.exe" --console series-s --execute
```

Choose your player at the account prompt. Pipeline preparation can take
several minutes and may resume when a save loads. Keep the prefix and
cache between launches. If a save appears missing, **check the data path
before starting a new game**.

On RDNA1, setup selects a 64×36 lighting grid and disables asynchronous
compute. The runtime checks mesh shader support automatically. For RDNA1
without native mesh shaders, setup also enables [mesh batch slot reuse](docs/vodka.md#reusing-vacant-mesh-slots).
On these cards with at least 7,936 MiB of reported VRAM, setup prefers
a [64-slot mesh pool](docs/vodka.md#nomesh-ring-capacity-on-8-gib-gpus).
Set `VICTORY_MESH_RING_SLOTS=32` after loading the environment for a
smaller pool. Set `VICTORY_MESH_FILL_BATCH=0` to disable slot reuse.

The RDNA1 NoMesh profile also stabilizes indirect lighting and preserves
more of its color in dark areas. See [Legacy rendering options](docs/vodka.md#legacy-0810-rendering-options)
for the individual lighting switches and optional wide dispatch modes.
The [optional LowSpec matrix shaders](docs/vodka.md#optional-lowspec-matrix-shaders)
can be tested separately after building the runtime.

[Configuration and troubleshooting](docs/GUIDE.md) covers memory settings,
logs and pipeline preparation.

On builds with **F10 → Picture → NoMesh recording**, you can test
[mesh command optimizations](docs/GUIDE.md#nomesh-recording) without
changing the resolution or lighting settings.

## Run the Linux checks

GitHub Actions runs these checks on Ubuntu for pull requests and pushes to
`main`. Run them from the repository root with the pinned Rust toolchain.
The setup test uses local Proton fixtures. No game files or GPU are required.

```bash
cargo fmt --all -- --check
bash tests/setup-ge.sh
python3 -B -m unittest discover -s tests
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

These checks cover the Linux host and portable runtime code, including shader
translation. They do not build the Windows executable or verify rendering under Proton.

## Further reading

- [Hardware, measured performance and known issues](docs/STATUS.md)
- [Architecture](docs/architecture.md) and [Vodka implementation notes](docs/vodka.md)
- [Investigate long gameplay pauses on Linux](docs/vodka.md#investigating-long-gameplay-pauses-on-linux) with `tasks/stall_watch.py`
- [Changelog](CHANGELOG.md), [credits](CREDITS.md) and [asset policy](docs/asset-policy.md)

Güffy is an independent project distributed under
[GPL-3.0-or-later](LICENSE). It is unaffiliated with the platform holder or
publisher. No game files or console SDKs are included.
