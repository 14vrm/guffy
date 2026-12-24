#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
mkdir -p target
exec 9>target/imgui.lock
flock 9
hash=8e1bbc76c71d74fef2fb85db7e7ca8eba13d6a86623c54992b60162db554ffdb
if [[ ! -f target/imgui-$hash/imgui.cpp ]]; then
  d=$(mktemp -d target/ui.XXXXXX)
  trap 'rm -rf "$d"' EXIT
  curl -fsSL --retry 3 https://codeload.github.com/ocornut/imgui/tar.gz/refs/tags/v1.91.9b -o "$d/src.tar.gz"
  echo "$hash  $d/src.tar.gz" | sha256sum -c - >&2
  mkdir "$d/source"
  tar -xzf "$d/src.tar.gz" --strip-components=1 -C "$d/source"
  mv "$d/source" "target/imgui-$hash"
fi
realpath "target/imgui-$hash"
