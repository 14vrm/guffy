"""Prepare pinned build inputs under target without installing a launcher."""
import fcntl
import hashlib
from pathlib import Path
import re
import subprocess
import sys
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


def checkout(repo, rev, path):
    def git(*args):
        subprocess.run(["git", "-C", str(path), *args], check=True)
    path.mkdir()
    git("init", "-q")
    git("fetch", "--depth=1", "--no-tags", f"https://github.com/{repo}.git", rev)
    git("checkout", "--detach", rev)


def prepare(tmp):
    if not (DEST / LEGACY).exists():
        vodka, legacy, src = tmp / "vodka", tmp / "legacy", tmp / "src"
        checkout("skuza-oss/vodka", VODKA, vodka)
        checkout("cgz12345/vodka-legacy", LEGACY, legacy)
        subprocess.run([sys.executable, str(legacy / "tools/prepare-vodka077.py"),
                        "--vodka", str(vodka), "--out", str(src),
                        "--ledger", str(tmp / "ledger.json")], check=True)
        inputs = tmp / "inputs"
        inputs.mkdir()
        for name in ("shaders", "third-party", "patches", "LICENSE"):
            (src / name).rename(inputs / name)
        (inputs / LEGACY).touch()
        inputs.rename(DEST)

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
        fcntl.flock(lock, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
            prepare(Path(tmp))
