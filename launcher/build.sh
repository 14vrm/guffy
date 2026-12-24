#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
ui=$(bash tasks/imgui.sh)
mkdir -p target/launcher
rustc --edition=2024 launcher/catalog.rs -o target/launcher/catalog
target/launcher/catalog > target/launcher/catalog.h
g++ -Itarget/launcher -std=c++17 -O2 -Wall -Wextra -I"$ui" -I"$ui/backends" -I"$ui/misc/cpp" \
  launcher/main.cpp "$ui"/{imgui,imgui_widgets,imgui_tables,imgui_draw,misc/cpp/imgui_stdlib,backends/imgui_impl_sdl2,backends/imgui_impl_sdlrenderer2}.cpp \
  $(pkg-config --cflags --libs sdl2 libpng) -o target/launcher/guffy
