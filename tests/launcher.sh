#!/usr/bin/env bash
# No downloads, title, driver load or real prefix.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
export HOME="$dir/home"
unset VICTORY_LOG_FILE VICTORY_FRAME_RATE VICTORY_UPSCALER VICTORY_DISPLAY_MODE VICTORY_DATA_DIR VICTORY_GAME_DIR PROTONPATH
app=$dir/app
data="$dir/save data"
game="$dir/game files"
proton="$dir/tool \$PATH"
root="$HOME/config \$(echo injection) files"
mkdir -p "$app"/{launcher,target/release,bin,tasks} "$proton" "$data" "$game"
cp "$repo/launcher/session.sh" "$app/launcher/"
cp "$repo/tasks/install_radv.py" "$app/tasks/"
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
[[ $VICTORY_DATA_DIR == "Z:$expected" && ! -v VICTORY_FRAME_RATE && ! -v VICTORY_UPSCALER && ! -v VICTORY_DISPLAY_MODE ]]
[[ $VICTORY_RESOLUTION == 1920x1080 && $VICTORY_VSYNC == 0 ]]
[[ $VICTORY_LOG_FILE == "Z:$PWD/runtime.log" ]]
echo "started $6" > runtime.log
echo launched
SH
chmod +x "$proton/proton"
mv "$app/target/release/guffy" "$app/target/release/planner"
cat > "$app/target/release/guffy" <<'SH'
#!/bin/bash
exec "$(dirname "$0")/planner" "$@" --vendor amd --device "${test_device:-0x73bf}" --vram 8192
SH
chmod +x "$app/target/release/guffy"
export expected="$data"
session(){ bash "$app/launcher/session.sh" "$1" "$root" "$game" "$data" "$proton" "${manifest:-}" 1920x1080 Shared Shared Shared 0 "${@:2}"; }
if session check; then exit 1;fi
session setup
session check
session play | grep -q launched
expected_console=series-x session play series-x | grep -q launched
grep -Fx 'started series-s' "$root/runtime.previous.log"
grep -Fx 'started series-x' "$root/runtime.log"
if session check ps5; then exit 1;fi
expect_status(){
  local status=0
  session check || status=$?
  [[ $status == "$1" ]] || { echo "Expected $1, got $status"; exit 1; }
}
for test_device in 0x73bf 0x747e 0x7550; do
  export test_device
  if [[ $test_device != 0x73bf ]]; then
    expect_status 1
    session setup
  fi
  expect_status 0
  [[ -d $root/cache/radv-${test_device#0x}/victory ]]
  session play | grep -q launched
done
# A source-only update needs a runtime build, never a RADV patch.
echo next > "$app/launcher/version"
mv "$app/bin/victory.exe" "$app/bin/old"
expect_status 43
mv "$app/bin/old" "$app/bin/victory.exe"
expect_status 0
export test_device=0x731f
manifest="$dir/source/driver.json"
mkdir "$dir/source"
echo '{"ICD":{"library_path":"./libvulkan_radeon.so","api_version":"1.4.0"}}' > "$manifest"
lib="$dir/source/libvulkan_radeon.so"
printf '\177ELF\002\001%012d\076\000' 0 > "$lib"
printf '%s\0' vkGetUnifiedMemoryFactsPENGVIN vkBindUnifiedMemoryPENGVIN vkCreateShadowPairPENGVIN >> "$lib"
expect_status 42
session setup
expect_status 0
echo updated > "$app/launcher/version"
echo payload > "$app/bin/victory.exe"
expect_status 0
! cmp -s "$app/bin/victory.exe" "$root/bin/victory.exe"
session play | grep -q launched
cmp "$app/bin/victory.exe" "$root/bin/victory.exe"
expect_status 0
echo changed >> "$lib"
expect_status 42
session setup
expect_status 0
mv "$dir/source" "$dir/removed"
expect_status 0
echo corrupted >> "$root/cache/pengvin-radv/driver/libvulkan_radeon.so"
expect_status 42
rm "$game/shaders.rpf"
if session check; then exit 1;fi
echo 'Launcher integration passed'
