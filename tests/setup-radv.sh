#!/usr/bin/env bash
# Exercise the release host planner with synthetic manifests. Never load the test library.
set -euo pipefail
repo="$(cd -- "$(dirname "$0")/.." && pwd)"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
export BITTERSWEET_RUNTIME="$root/runtime" BITTERSWEET_CACHE_DIR="$root/test cache"
export XDG_DATA_HOME="$root/data"
mkdir -p "$root/target/release" "$root/tasks" "$root/source"
cp "$repo/setup.sh" "$root/"
cp "$repo/tasks/install_radv.py" "$root/tasks/"
export TEST_HOST_PLANNER="$repo/target/release/bittersweet"
[[ -x "$TEST_HOST_PLANNER" ]] || { echo "Build bittersweet in release mode first" >&2; exit 1; }
cd "$root"
cat >target/release/bittersweet <<'SH'
#!/usr/bin/env bash
exec "$TEST_HOST_PLANNER" "$@" --vendor amd --device 0x731f --vram 8192
SH
chmod +x target/release/bittersweet
setup() { ./setup.sh --proton none --non-interactive --no-sysctl "$@"; }
if setup >missing.log 2>&1; then exit 1; fi
grep -q 'requires PengVIn Mesa' missing.log
echo '{"file_format_version":"1.0.1","ICD":{"library_path":"./libvulkan_radeon.so","api_version":"1.4.0"}}' > source/driver.json
printf '\177ELF\002\001%012d\076\000' 0 > source/libvulkan_radeon.so
if setup --radv-icd source/driver.json >stock.log 2>&1; then exit 1; fi
grep -q 'driver lacks' stock.log
printf '%s\0' vkGetUnifiedMemoryFactsPENGVIN vkBindUnifiedMemoryPENGVIN vkCreateShadowPairPENGVIN >> source/libvulkan_radeon.so
setup --radv-icd source/driver.json
mv source moved
setup
export VK_ICD_FILENAMES=/bad VK_ADD_DRIVER_FILES=/bad VICTORY_DATA_DIR=preserved
runtime/launch.sh bash -ec '
  [[ -z ${VK_ICD_FILENAMES+x} && -z ${VK_ADD_DRIVER_FILES+x} ]]
  [[ $VICTORY_DATA_DIR == preserved && -f "$VK_DRIVER_FILES" ]]
  [[ -d $MESA_SHADER_CACHE_DIR && -d $VKD3D_SHADER_CACHE_PATH ]]
  [[ -d ${VICTORY_CACHE_DIR#Z:} ]]
  test -f "$(jq -r .ICD.library_path "$VK_DRIVER_FILES")"
'
echo damaged >> "$BITTERSWEET_CACHE_DIR/pengvin-radv/driver/libvulkan_radeon.so"
if runtime/launch.sh true; then exit 1; fi
setup --radv-icd moved/driver.json
runtime/launch.sh true
