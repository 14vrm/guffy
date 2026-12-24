#!/usr/bin/env bash
# Check the installed desktop exports without installing a runtime or
# changing the user's installed apps.
set -euo pipefail
id=io.github._14vrm.Guffy
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
export FLATPAK_USER_DIR=$dir
flatpak install --user --no-deps --noninteractive -y target/Guffy-x86_64.flatpak
share=$dir/exports/share
entry=$share/applications/$id.desktop
desktop-file-validate "$entry"
grep -Fx "Icon=$id" "$entry"
grep -Fx "StartupWMClass=$id" "$entry"
test -s "$share/icons/hicolor/256x256/apps/$id.png"
