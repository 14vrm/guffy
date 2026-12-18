"""Prepare pinned build inputs under target without installing a launcher."""
import os
import hashlib
import gzip
from pathlib import Path
import re
import subprocess
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
VODKA = "6a4f304a73eb96a7ba3504a956ec93f4d6527614"
LEGACY = "89e7e3bd9da594239dbc4f1847b14e68c8edd8ed"
DEST = TARGET / "vodka-inputs"


def fetch(url, path, digest):
    if path.exists() and hashlib.sha256(path.read_bytes()).hexdigest() == digest:
        return
    with urllib.request.urlopen(url, timeout=90) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"checksum mismatch for {url}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def checkout(repo, rev, path, paths):
    def git(*args):
        subprocess.run(["git", "-C", str(path), "-c", "core.autocrlf=false", *args], check=True)
    path.mkdir()
    git("init", "-q")
    git("remote", "add", "origin", f"https://github.com/{repo}.git")
    git("config", "remote.origin.promisor", "true")
    git("config", "remote.origin.partialclonefilter", "blob:none")
    git("fetch", "--filter=blob:none", "--depth=1", "--no-tags", "origin", rev)
    git("sparse-checkout", "set", "--no-cone", *("/" + path for path in paths))
    git("checkout", "--detach", rev)


def verify(inputs):
    digest = hashlib.sha256()
    for path in sorted(inputs.rglob("*")):
        if path.is_file() and path.name != LEGACY:
            name = path.relative_to(inputs).as_posix().encode()
            digest.update(name + b"\0" + hashlib.sha256(path.read_bytes()).digest())
    if digest.hexdigest() != "6ac76a90bfd9008bdca066a876eb6b3ea86e32881f315efdc585f8d054edbf16":
        raise ValueError(f"Unexpected Vodka build inputs in {inputs}")


def prepare(tmp):
    if not (DEST / LEGACY).exists():
        vodka, legacy = tmp / "vodka", tmp / "legacy"
        checkout("skuza-oss/vodka", VODKA, vodka, ["LICENSE", "third-party", "shaders"])
        checkout("cgz12345/vodka-legacy", LEGACY, legacy,
                 ["tools/vodka077_candidate", "tools/prepare_vodka_shaders.py",
                  "larp/shaders/replace/no_ray_query.hlsli"])
        overlay = legacy / "tools/vodka077_candidate"
        packed = b"".join(part.read_bytes() for part in sorted(overlay.glob("legacy-overlay.patch.gz.*")))
        if hashlib.sha256(packed).hexdigest() != "5ca2995df4d86c5d30332df7175e4598ca49e9287be515c89d30009954146b6e":
            raise ValueError("Unexpected Legacy overlay")
        subprocess.run(["git", "-C", str(vodka), "apply", "--include=shaders/*",
                        "--include=patches/*", "--whitespace=nowarn", "-"],
                       input=gzip.decompress(packed), check=True)
        from runpy import run_path
        variants = run_path(str(legacy / "tools/prepare_vodka_shaders.py"))
        variants["prepare"](vodka, legacy / "larp/shaders/replace")
        inputs = tmp / "inputs"
        inputs.mkdir()
        for name in ("shaders", "third-party", "patches", "LICENSE"):
            (vodka / name).rename(inputs / name)
        verify(inputs)
        (inputs / LEGACY).touch()
        inputs.rename(DEST)
    else:
        verify(DEST)

    build = (ROOT / "crates/victory-gpu/build.rs").read_text()
    sdk = re.search(r'const SDK: &str = "([0-9a-f]{40})";', build)[1]
    files = re.findall(r'// sha256: ([0-9a-f]{64})\s*\(\s*"([^"]+)"', build)
    if not files:
        raise ValueError("missing FidelityFX dependencies")
    for digest, path in files:
        fetch(f"https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/{sdk}/{path}",
              TARGET / "ffx-fg-v2.4.0/stock" / path, digest)


if __name__ == "__main__":
    TARGET.mkdir(exist_ok=True)
    with (TARGET / "vodka-inputs.lock").open("a") as lock:
        if os.name == "nt":
            import msvcrt
            import time
            while True:
                try:
                    msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except PermissionError:
                    time.sleep(1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
            prepare(Path(tmp))
