#!/usr/bin/env bash
# Package the same native build as the AppImage. No SDK or root install.
set -euo pipefail
root=$1
dir=$2
id=io.github._14vrm.Guffy
build=$dir/flatpak
files=$build/files
mkdir -p "$files"/{bin,guffy} "$build/var"
cp -a "$root"/{guffy,launcher,tasks,target,setup.sh,LICENSE,NOTICE,CREDITS.md,*-LICENSE.txt} "$files/guffy/"
if [[ -d $root/bin ]]; then
  cp -a "$root/bin" "$files/guffy/"
else
  cp "$root/source.tar" "$files/guffy/"
fi
cp -a "$root/usr/share" "$files/"
cat > "$files/bin/guffy" <<'RUN'
#!/bin/bash
set -eu
cd /app/guffy
exec ./guffy "$@"
RUN
chmod +x "$files/bin/guffy"
cat > "$build/metadata" <<EOF
[Application]
name=$id
runtime=org.gnome.Platform/x86_64/51
sdk=org.gnome.Sdk/x86_64/51
EOF
flatpak build-finish --command=guffy --share=ipc --socket=wayland --socket=fallback-x11 \
  --device=dri --filesystem=host --talk-name=org.freedesktop.Flatpak "$build"
flatpak build-export "$dir/repo" "$build" stable
flatpak build-bundle --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
  "$dir/repo" "$dir/Guffy-x86_64.flatpak" "$id" stable
mv "$dir/Guffy-x86_64.flatpak" target/
