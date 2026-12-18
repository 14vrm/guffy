# bittersweet

An experimental Linux/Proton compatibility layer for Xbox Series X|S titles,
with a new [Vodka-based runtime](docs/vodka.md) on the local `vodka` branch.
Bittersweet still handles Linux setup, Proton, configuration and launching.
The runtime translates console graphics to D3D12 and VKD3D-Proton translates
D3D12 to Vulkan. No game files are included.

**RX 5700 testing reached the end of the first mission and reloaded a
Key Lento save. Interior exposure, reflections and frame pacing remain open.** See [validation notes](docs/vodka.md).

## Build and run on Linux

Install Git, Python 3, Microsoft DirectX Shader Compiler (Linux x86_64
`dxc` on PATH or set `DXC` to its absolute path), Rust through rustup, Clang/LLVM with LLD, and a working Vulkan
driver. AMD testing uses RADV. Cross-compilation uses
[cargo-xwin](https://github.com/rust-cross/cargo-xwin).
Keep your game files outside this repository.

```bash
# From the existing local checkout with the vodka branch
cd /mnt/D/bittersweet
git switch vodka
cargo install --locked cargo-xwin
cargo xwin build --target x86_64-pc-windows-msvc \
  -p victory --release --locked -j2
```

Prepare Proton and the host environment. Replace the Proton path with your
installed GE-Proton11-19 x86_64 directory. Rerun setup after updating
to refresh the generated environment. For a new installation, this creates the prefix outside the checkout.

```bash
./setup.sh --proton /path/to/GE-Proton \
  --prefix "$HOME/.local/share/bittersweet/prefix" --init-prefix --no-sysctl
source .runtime/bittersweet.env
source .runtime/prefix.env
```

The RDNA1 NoMesh plan uses a 64×36 diffuse lighting grid and leaves
async compute off. To use 80×45, export `VICTORY_AMBIENT_PROBE_GRID=80`
after sourcing the environment.

Set your game directory using Wine's Windows path format.
`Z:\games\GTA6` below means `/games/GTA6` on Linux; replace it with your path.
These are conservative test settings, not a fix for world-loading memory use.
The texture limit caps background uploads in addition to the driver's VRAM
budget. The commit reserve leaves headroom in physical RAM and Windows commit.

```bash
export VICTORY_GAME_DIR='Z:\games\GTA6'
export SteamAppId=0 STEAM_COMPAT_APP_ID=0
export VICTORY_TEXTURE_BUDGET_MB=2048 VICTORY_COMMIT_RESERVE_MB=2048
export VICTORY_VSYNC=0
unset VICTORY_KEYS

"$PROTONPATH/proton" run \
  "$PWD/target/x86_64-pc-windows-msvc/release/victory.exe" \
  run "$VICTORY_GAME_DIR\\game_scarlett_master.exe" --console series-s --execute
```

Select your player manually and use the menu to start. Leave `VICTORY_KEYS`
unset: it injects timed input and can advance prompts or menu choices.
First runs can stutter during shader compilation. Caches and
saves default to the external Wine prefix; see
[victory.example.toml](victory.example.toml) to configure their locations.

After rebuilding, you can warm pipelines observed in earlier runs before
loading the world. Use the same Proton prefix and environment as above.

```bash
"$PROTONPATH/proton" run \
  "$PWD/target/x86_64-pc-windows-msvc/release/victory.exe" \
  translate --pipelines --cache --early-only --jobs 1 \
  "$VICTORY_GAME_DIR\\shaders.rpf"
```

Leave out `--early-only` to attempt every pipeline in the archive. The
first full compile can take longer, and the game can still create pipelines
that only appear at runtime.

For host checks run `cargo run -p bittersweet -- doctor`. Repeat the Cargo
build and setup steps after local updates. Reuse the same prefix and omit
`--init-prefix` for an initialized prefix.

## Details

[Runtime status](docs/STATUS.md) · [Architecture](docs/architecture.md) ·
[Upstream Windows guide](docs/GUIDE.md) · [Credits](CREDITS.md) ·
[Asset policy](docs/asset-policy.md)

GPL-3.0-or-later; see [LICENSE](LICENSE). This independent project is not
affiliated with the platform holder or publisher. Supply your own legally
obtained title files. No retail binaries, game assets or console SDKs ship here.
