#!/usr/bin/env bash
# Native Linux AppImage. Pass a local Proton release directory to preinstall it.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked --release -p guffy
bash launcher/build.sh
ui=$(bash tasks/imgui.sh)
dir=$(mktemp -d target/bundle.XXXXXXXX)
trap 'rm -rf "$dir"' EXIT
root=$dir/AppDir
mkdir -p "$root"/{launcher,lib,tasks,target/release}
cp launcher/{guffy.png,session.sh} "$root/launcher"
id=io.github._14vrm.Guffy
share=$root/usr/share
icons=$share/icons/hicolor/256x256/apps
mkdir -p "$icons" "$share/applications"
if command -v magick >/dev/null;then resize=magick;else resize=convert;fi
"$resize" launcher/guffy.png -resize 256x256 -gravity center -background none -extent 256x256 "$icons/$id.png"
cp "$icons/$id.png" "$root/$id.png"
cp target/launcher/guffy "$root/"
cp target/release/guffy "$root/target/release"
cp setup.sh LICENSE NOTICE CREDITS.md "$root"
cp tasks/install_radv.py "$root/tasks"
cp "$ui/LICENSE.txt" "$root/IMGUI-LICENSE.txt"
git rev-parse HEAD > "$root/launcher/version"
if [[ -n ${1:-} ]]; then
  mkdir -p "$root/bin"
  cp "$1/victory.exe" "$root/bin/"
  shaders="$1/shader-replace"
  if [[ ! -d $shaders ]];then shaders="$1/../../shader-replace";fi
  cp -a "$shaders" "$root/bin/"
else
  git archive --format=tar HEAD > "$root/source.tar"
fi
for name in libSDL2-2.0.so.0 libpng16.so.16; do
  file=$(ldd "$root/guffy" | awk -v name="$name" '$1==name {print $3}')
  cp -L "$file" "$root/lib/$name"
done
if [[ -f /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf ]];then
  cp /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf "$root/launcher/font.ttf"
  cp /usr/share/doc/fonts-dejavu-core/copyright "$root/FONT-LICENSE.txt"
else
  cp /usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf "$root/launcher/font.ttf"
  cp /usr/share/licenses/adwaita-fonts/LICENSE "$root/FONT-LICENSE.txt"
fi
for copyright in /usr/share/doc/{libsdl2-2.0-0,libpng16-16t64,libpng16-16}/copyright /usr/share/licenses/{sdl2,sdl2-compat,libpng}/LICENSE;do
  if [[ -f $copyright ]];then cp "$copyright" "$root/$(basename "$(dirname "$copyright")")-LICENSE.txt";fi
done
cat > "$root/$id.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Güffy
Exec=guffy
Icon=$id
StartupWMClass=$id
Categories=Game;
Terminal=false
DESKTOP
cp "$root/$id.desktop" "$share/applications/"
desktop-file-validate "$root/$id.desktop"
ln -s "$id.png" "$root/.DirIcon"
if [[ ${GUFFY_FLATPAK:-0} == 1 ]]; then
  bash launcher/flatpak.sh "$root" "$dir"
fi
cat > "$root/AppRun" <<'RUN'
#!/bin/bash
set -e
cd "$(dirname "$0")"
export GUFFY_LD_PATH="${LD_LIBRARY_PATH-}"
export LD_LIBRARY_PATH="$PWD/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec ./guffy "$@"
RUN
chmod +x "$root/AppRun"
runtime=target/type2-20251108
if [[ ! -f $runtime ]];then
  curl -fsSL --retry 3 https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 -o "$dir/runtime"
  mv "$dir/runtime" "$runtime"
fi
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c -
mksquashfs "$root" "$dir/data" -noappend -all-root -comp zstd -no-progress -processors 2
cat "$runtime" "$dir/data" > "$dir/Guffy-x86_64.AppImage"
chmod +x "$dir/Guffy-x86_64.AppImage"
mv "$dir/Guffy-x86_64.AppImage" target/
