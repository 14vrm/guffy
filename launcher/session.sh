#!/usr/bin/env bash
# Every user value is passed as one argument. Never evaluate the launcher file.
set -eo pipefail
umask 077
if [[ -f /.flatpak-info && $PWD == /app/guffy ]]; then
  # Use the host path of this exact deployment, even across an update.
  bundle=$(sed -n 's/^app-path=//p' /.flatpak-info)
  [[ $bundle == /*/files ]] || { echo "Cannot locate the Flatpak deployment." >&2; exit 1; }
  exec flatpak-spawn --host --directory=/ bash "$bundle/guffy/launcher/session.sh" "$@"
fi
if [[ -v GUFFY_LD_PATH ]];then export LD_LIBRARY_PATH="$GUFFY_LD_PATH";fi
app=$(cd "$(dirname "$0")/.." && pwd)
op=$1 root=$2 game=$3 saves=$4 proton=$5 icd=$6 resolution=$7
shift 9
vsync=$2 console=${3:-series-s}
fail(){ echo "$*" >&2; exit 1; }
[[ $console == series-s || $console == series-x ]] || fail "Invalid console profile."
for path in "$root" "$game" "$saves" "$proton" "$icd"; do
  [[ -z $path || ( $path = /* && $path != *:* && $path != *$'\n'* && $path != *$'\r'* ) ]] ||
    fail 'Use absolute Linux paths without colons or line breaks.'
done
[[ -n $root && $root != / && $root != "$game" ]] || fail 'Choose a separate launcher directory.'
[[ -f "$game/game_scarlett_master.exe" && -f "$game/shaders.rpf" ]] || fail 'Select the game folder containing the executable and shaders.rpf.'
[[ -z $saves || -d $saves ]] || fail 'The selected save data folder is missing.'
export SteamAppId=0 STEAM_COMPAT_APP_ID=0
export GUFFY_CACHE_DIR="$root/cache" GUFFY_RUNTIME="$root/runtime"
prefix="$root/prefix"
exe="$root/bin/victory.exe"
stamp="$root/runtime/ready"
identity(){ printf '%s\0' "$root" "$proton" "$icd" "$(cat "$app/launcher/version" 2>/dev/null || echo source)" | sha256sum; }
cache="$GUFFY_CACHE_DIR/pengvin-radv"
managed=0
if [[ $op == check ]]; then command -v python3 >/dev/null || fail "Install Python to check the driver."; fi
revision=0dd61cbbc2172b580312b50c551c752cc0206806
default="${XDG_DATA_HOME:-$HOME/.local/share}/PengVIn/deps/mesa-inst/share/vulkan/icd.d/radeon_icd.x86_64.json"
driver_current(){
  local source="${icd:-$default}"
  if [[ ! -f $source ]]; then
    # A staged install remains usable without its original build directory.
    source="$cache/driver/radeon.json"
    if [[ -z $icd && -f $cache/managed-revision ]]; then
      [[ $(cat "$cache/managed-revision") == "$revision" ]] || return 1
    fi
  fi
  python3 "$app/tasks/install_radv.py" --check "$source" "$cache" 2>/dev/null
}
stage_runtime(){
  install -m755 "$build/victory.exe" "$exe.new"
  mv "$exe.new" "$exe"
  if [[ -d "$build/shader-replace" ]]; then
    cp -a "$build/shader-replace" "$root/bin/shader-replace.new.$$"
    if [[ -d "$root/bin/shader-replace" ]]; then mv "$root/bin/shader-replace" "$root/bin/shader-replace.old.$$"; fi
    mv "$root/bin/shader-replace.new.$$" "$root/bin/shader-replace"
    rm -rf "$root/bin/shader-replace.old.$$"
  fi
}
verify(){
  # 42 is reserved for an RDNA1 driver that actually needs installation.
  local plan
  plan=$("$app/target/release/guffy" plan) || fail 'Cannot detect the GPU.'
  if grep -q '^export VK_DRIVER_FILES=' <<<"$plan"; then
    driver_current || { echo 'Missing or outdated patched RADV.' >&2; exit 42; }
    grep -q '^export VK_DRIVER_FILES=' "$GUFFY_RUNTIME/guffy.env" || fail 'Refresh the GPU plan.'
  elif grep -q '^export VK_DRIVER_FILES=' "$GUFFY_RUNTIME/guffy.env" 2>/dev/null; then
    fail 'Refresh the GPU plan.'
  fi
  [[ -x $exe && -f $stamp && -f $GUFFY_RUNTIME/prefix.env ]] || fail 'Run setup to prepare this installation.'
  # A GPU swap can change tuning and cache location without changing the ICD.
  [[ $(grep '^export GUFFY_RADV_DEVICE=' <<<"$plan" || :) == "$(grep '^export GUFFY_RADV_DEVICE=' "$GUFFY_RUNTIME/guffy.env" || :)" ]] ||
    fail 'Refresh the GPU plan for the selected adapter.'
  source "$GUFFY_RUNTIME/guffy.env"
  source "$GUFFY_RUNTIME/prefix.env"
  [[ -x $PROTONPATH/proton && -d $WINEPREFIX && $WINEPREFIX -ef "$prefix/pfx" ]] || fail 'Proton or its prefix is missing.'
  [[ -z $proton || $proton -ef "$PROTONPATH" ]] || fail 'Set up the selected Proton version.'
  if [[ $(cat "$stamp") != "$(identity)" ]]; then
    [[ -x "$app/bin/victory.exe" ]] || exit 43
    # Read-only startup check. Refresh bundled files only on explicit Play.
    if [[ $op == play ]]; then
      build="$app/bin"
      stage_runtime
      identity > "$stamp"
    fi
  fi
}
case "$op" in
check) verify;;
setup)
  mkdir -p "$GUFFY_RUNTIME" "$root/bin" "$GUFFY_CACHE_DIR"
  rm -f "$stamp"
  export CARGO_BUILD_JOBS=2
  if [[ -x "$app/bin/victory.exe" ]]; then
    build="$app/bin"
  else
    echo 'Preparing the Proton runtime'
    src="$app"
    if [[ -f $app/source.tar ]]; then
      src="$root/source/$(identity | cut -c1-16)"
      mkdir -p "$src"
      tar -xf "$app/source.tar" -C "$src"
    fi
    export CARGO_TARGET_DIR="$root/build"
    cd "$src"
    build="$root/build/x86_64-pc-windows-msvc/release"
    command -v cargo >/dev/null || fail 'Install Rust with rustup before the first setup.'
    [[ -x ${DXC:-} ]] || command -v dxc >/dev/null || fail 'Install Linux DXC or set DXC to its full path.'
    (cd "$src" && { cargo xwin --version >/dev/null 2>&1 || cargo install --locked cargo-xwin; } &&
      cargo xwin build --release --locked --target x86_64-pc-windows-msvc -p victory -j2)
  fi
  stage_runtime
  echo 'Checking graphics hardware'
  "$app/target/release/guffy" plan --write "$GUFFY_RUNTIME" >/dev/null
  args=()
  if grep -q '^export VK_DRIVER_FILES=' "$GUFFY_RUNTIME/guffy.env"; then
    if driver_current; then
      echo 'Reusing verified patched RADV'
    elif [[ -n $icd ]]; then
      args+=(--radv-icd "$icd")
    else
      if [[ ! -f $default ]]; then
        echo 'Building a private copy of patched RADV'
        managed=1
        export XDG_DATA_HOME="$root/deps"
        work="$root/deps/pengvin-src"
        mkdir -p "$XDG_DATA_HOME"
        if [[ ! -d $work/.git ]]; then git clone --filter=blob:none https://github.com/bit-twins/PengVIn-for-RDNA1.git "$work"; fi
        (cd "$work" && git checkout --detach "$revision" &&
          unset CARGO_TARGET_DIR RUSTUP_TOOLCHAIN && cargo build --locked --release -p pengvin -j2 && ./target/release/pengvin setup mesa)
      fi
      args+=(--radv-icd "${XDG_DATA_HOME:-$HOME/.local/share}/PengVIn/deps/mesa-inst/share/vulkan/icd.d/radeon_icd.x86_64.json")
    fi
  fi
  bash "$app/setup.sh" --non-interactive --no-sysctl --prefix "$prefix" --proton "${proton:-auto}" --init-prefix "${args[@]}"
  [[ -d "$prefix/pfx/drive_c" ]] || fail 'Proton could not initialize the prefix. Check launcher.log.'
  if [[ ${managed:-0} == 1 ]]; then
    echo "$revision" > "$cache/managed-revision"
  elif (( ${#args[@]} )); then
    rm -f "$cache/managed-revision"
  fi
  identity > "$stamp"
  verify;;
play)
  verify
  cd "$root"
  export VICTORY_GAME_DIR="Z:${game//\//\\}" SteamAppId=0 STEAM_COMPAT_APP_ID=0
  # Wine may detach the runtime from the launcher's redirected stderr.
  # The runtime writer replaces this file on start. Keep one comparison run.
  if [[ -z ${VICTORY_LOG_FILE:-} ]]; then
    if [[ -f runtime.log && ! -L runtime.log ]]; then
      mv -fT runtime.log runtime.previous.log
    fi
    export VICTORY_LOG_FILE="Z:$root/runtime.log"
  fi
  printf 'Runtime log %s\nShader cache %s\n' "$VICTORY_LOG_FILE" "${VICTORY_CACHE_DIR:-default}"
  export VICTORY_RESOLUTION="$resolution"
  [[ $vsync == Default ]] || export VICTORY_VSYNC=$vsync
  if [[ -n $saves ]];then export VICTORY_DATA_DIR="Z:$saves";fi
  if [[ -f $app/launcher/font.ttf ]];then export GUFFY_OVERLAY_FONT="Z:$app/launcher/font.ttf";fi
  unset VICTORY_KEYS
  exec "$PROTONPATH/proton" run "$exe" run "$VICTORY_GAME_DIR\\game_scarlett_master.exe" --console "$console" --execute;;
*) exit 2;;
esac
