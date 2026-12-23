#!/usr/bin/env bash
# Offline GE releases, including a multi-architecture release listing ARM first.
set -euo pipefail
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
cp "$(dirname "$0")/../setup.sh" "$root/"
cd "$root"
mkdir -p bin target/release
# Keep the GE download fixture independent of the machine's installed GPU.
cat >target/release/bittersweet <<'SH'
#!/usr/bin/env bash
if [[ $1 == plan ]]; then : > "$3/bittersweet.env"; fi
SH
chmod +x target/release/bittersweet
export PATH="$root/bin:$PATH" BITTERSWEET_RUNTIME="$root/runtime" XDG_CACHE_HOME="$root/cache"
cat >bin/gh <<'SH'
#!/usr/bin/env bash
cat "$BITTERSWEET_RUNTIME.json"
SH
chmod +x bin/gh
for stem in GE-Proton11-12 GE-Proton11-19-x86_64; do
  tag="${stem%-x86_64}"
  mkdir -p "$stem"
  printf '#!/usr/bin/env bash\nexit 99\n' > "$stem/proton"
  chmod +x "$stem/proton"
  tar czf "$stem.tar.gz" "$stem/proton"
  sha512sum "$stem.tar.gz" >"$stem.sha512sum"
  cat >runtime.json <<JSON
{"tag_name":"$tag","assets":[
{"name":"$tag-aarch64.tar.gz","browser_download_url":"file:///nonexistent"},
{"name":"$tag-aarch64.sha512sum","browser_download_url":"file:///nonexistent"},
{"name":"$stem.tar.gz","browser_download_url":"file://$root/$stem.tar.gz"},
{"name":"$stem.sha512sum","browser_download_url":"file://$root/$stem.sha512sum"}]}
JSON
  for run in 1 2; do
    ./setup.sh --proton auto --non-interactive --no-sysctl
    source runtime/prefix.env
    [[ "$PROTONPATH" == "$root/runtime/proton-ge/$stem" && -x "$PROTONPATH/proton" ]]
    bash -n runtime/launch.sh
  done
done
printf '%0128d\n' 0 >"$stem.sha512sum"
if ./setup.sh --force --proton auto --non-interactive --no-sysctl >failed.log 2>&1; then
  exit 1
fi
grep -q 'SHA-512 mismatch' failed.log
