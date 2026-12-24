#!/usr/bin/env bash
# No downloads, title, driver load or real prefix.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
export HOME="$dir/home"
unset VICTORY_DATA_DIR VICTORY_GAME_DIR PROTONPATH
app=$dir/app
data="$dir/save data"
game="$dir/game files"
proton="$dir/tool \$PATH"
root="$HOME/config \$(echo injection) files"
mkdir -p "$app"/{launcher,target/release,bin} "$proton" "$data" "$game"
cp "$repo/launcher/session.sh" "$app/launcher/"
cp "$repo/setup.sh" "$app/"
cp "$repo/target/release/guffy" "$app/target/release/"
touch "$game/game_scarlett_master.exe" "$game/shaders.rpf" "$app/bin/victory.exe"
chmod +x "$app/bin/victory.exe"
cat > "$proton/proton" <<'SH'
#!/bin/bash
set -eu
if [[ $2 == wineboot ]];then mkdir -p "$WINEPREFIX/drive_c"; exit 0;fi
[[ $1 == run && $3 == run && $5 == --console && $6 == "${expected_console:-series-s}" && $7 == --execute ]]
[[ $4 == "$VICTORY_GAME_DIR\\game_scarlett_master.exe" ]]
[[ $VICTORY_DATA_DIR == "Z:$expected" && $VICTORY_FRAME_RATE == 40 && $VICTORY_UPSCALER == "${expected_scaler:-2}" ]]
[[ $VICTORY_RESOLUTION == 1920x1080 && $VICTORY_VSYNC == 0 ]]
[[ $GUFFY_GRAPHICS == "${expected_graphics:-}" ]]
echo launched
SH
chmod +x "$proton/proton"
mv "$app/target/release/guffy" "$app/target/release/planner"
cat > "$app/target/release/guffy" <<'SH'
#!/bin/bash
exec "$(dirname "$0")/planner" "$@" --vendor amd --device 0x73bf --vram 8192
SH
chmod +x "$app/target/release/guffy"
export expected="$data"
session(){ bash "$app/launcher/session.sh" "$1" "$root" "$game" "$data" "$proton" '' 1920x1080 40 "${scaler:-2}" Default 0 "${@:2}"; }
if session check; then exit 1;fi
session setup
session check
session play | grep -q launched
export expected_console=series-x expected_scaler=4 expected_graphics=$'texture_quality=high\ngrass_lod=0.8\n'
scaler=3 session play series-x "$expected_graphics" | grep -q launched
if session check ps5; then exit 1;fi
rm "$game/shaders.rpf"
if session check; then exit 1;fi
echo 'Launcher integration passed'
