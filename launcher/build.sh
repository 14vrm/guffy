#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
ui=$(bash tasks/imgui.sh)
mkdir -p target/launcher
rustc --edition=2024 launcher/catalog.rs -o target/launcher/catalog
target/launcher/catalog > target/launcher/catalog.h
rustc --edition=2024 --test launcher/shared.rs -o target/launcher/shared-tests
target/launcher/shared-tests
rustc --edition=2024 --crate-type=staticlib -O launcher/shared.rs -o target/launcher/libshared.a
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="guffy"))')
g++ -DGUFFY_VERSION="\"$version\"" -Itarget/launcher -std=c++17 -O2 -Wall -Wextra -I"$ui" -I"$ui/backends" -I"$ui/misc/cpp" \
  launcher/main.cpp "$ui"/{imgui,imgui_widgets,imgui_tables,imgui_draw,misc/cpp/imgui_stdlib,backends/imgui_impl_sdl2,backends/imgui_impl_sdlrenderer2}.cpp \
  target/launcher/libshared.a -ldl -pthread $(pkg-config --cflags --libs sdl2 libpng) -o target/launcher/guffy
