# Bittersweet

Bittersweet is an experimental Linux compatibility layer for Xbox Series X|S
software. Its Vodka-based runtime translates console graphics to Direct3D 12.
Proton and VKD3D-Proton run that workload on Vulkan. Bittersweet handles
hardware detection, setup and configuration.

**What works today?** On a Radeon RX 5700, testing reached the end of the
first mission and loaded a save inside the Key Lento house. Interior lighting,
reflections, save reliability and frame pacing still have known issues.
[Check the tested hardware and limitations](docs/STATUS.md) before installing.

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
git clone https://github.com/Dany0443/bittersweet.git
cd bittersweet
cargo install --locked cargo-xwin
cargo xwin build --locked --release --target x86_64-pc-windows-msvc -p victory -j2
```

The executable is named `victory.exe`. A native Linux build of the
`bittersweet` command provides host diagnostics only.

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
./setup.sh --proton auto --prefix "$HOME/.local/share/bittersweet/prefix" \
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
source .runtime/bittersweet.env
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

Bittersweet is an independent project distributed under
[GPL-3.0-or-later](LICENSE). It is unaffiliated with the platform holder or
publisher. No game files or console SDKs are included.
