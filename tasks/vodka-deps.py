"""Prepare pinned build inputs under target without installing a launcher."""
import argparse
import os
import hashlib
import gzip
from pathlib import Path
import re
import shutil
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


def install_inputs(inputs, dest):
    """Publish verified inputs under the caller's lock, even after a partial cache restore."""
    verify(inputs)
    (inputs / LEGACY).touch()
    # The staging directory is temporary and on the same filesystem as dest.
    previous = inputs.parent / "previous"
    if dest.exists():
        dest.rename(previous)
    try:
        inputs.rename(dest)
    except OSError:
        if previous.exists():
            previous.rename(dest)
        raise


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
        install_inputs(inputs, DEST)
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


# Optional GPU experiment from sazory28/vodka-nomesh-lowspec (GPL-3.0).
LOWSPEC = "f36ee5c9100918a3d016486db09252be87bb2627"
MATMUL = {
    "7de0f9db96ddd295": (
        "384038d63ae5c7ee8e174bebc8618ca781e972cfdf600b7d0d9ed3e118d92647",
        "6bd41ce78a6842b2fce4502ade0b22d5a53e28c2e9dd64a1a6b56da9de4148d0",
    ),
    "b22a16a178976e1b": (
        "6e45779795e6b630e818bf1c8359842879682ddd2664874c0aa122e7a2b1b9a9",
        "fd1aedcabf04d3e82b9b7f6e2e3fbeb956ffe7431cccc88dda2d0914c8c9ba7f",
    ),
}


def matmul_pack():
    base = TARGET / "shader-replace"
    output = TARGET / "lowspec-matmul"
    if output.exists():
        raise FileExistsError(f"Move {output} aside before rebuilding the optional pack")
    for sub in ("", "heap-2097152", "no-ray", "no-ray/heap-2097152"):
        if not any((base / sub).glob("*.dxil")):
            raise FileNotFoundError(f"Build the Proton runtime first, missing shaders in {base / sub}")
    url = f"https://raw.githubusercontent.com/sazory28/vodka-nomesh-lowspec/{LOWSPEC}/shaders"
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        pack = Path(tmp) / "pack"
        shutil.copytree(base, pack, ignore=shutil.ignore_patterns("compact-views"))
        for shader, hashes in MATMUL.items():
            for variant, digest in zip(("", "heap-2097152"), hashes, strict=True):
                folder = f"nomesh-variants/{variant}" if variant else "replace"
                name = f"{shader}.compute.hlsl"
                source = TARGET / "lowspec-inputs" / LOWSPEC / folder / name
                fetch(f"{url}/{folder}/{name}", source, digest)
                dest = pack / variant / f"{shader}.compute.dxil"
                if dest.exists():
                    raise FileExistsError(f"Refusing to replace existing shader {dest}")
                subprocess.run([os.environ.get("DXC", "dxc"), "-nologo", "-T", "cs_6_6",
                                "-E", "main", "-HV", "2021", "-O3", "-Qstrip_reflect",
                                str(source), "-Fo", str(dest)], check=True)
        pack.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matmul-pack", action="store_true",
                        help="build the optional LowSpec matrix shaders after a normal runtime build")
    args = parser.parse_args()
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
        if args.matmul_pack:
            matmul_pack()
        else:
            with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
                prepare(Path(tmp))
