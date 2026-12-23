"""Stage a trusted PengVIn Mesa install for Bittersweet's RDNA1 launch plan."""

import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile


def install(manifest: Path, root: Path):
    if not root.is_absolute() or any(c in str(root) for c in ":\n\r"):
        raise ValueError("use an absolute cache path without colons or newlines")
    doc = json.loads(manifest.read_text())
    icd = doc["ICD"]
    library = manifest.parent / icd["library_path"]
    if library.name != "libvulkan_radeon.so" or icd.get("library_arch", "64") != "64":
        raise ValueError("expected a 64-bit RADV ICD")
    data = library.read_bytes()
    if not data.startswith(b"\x7fELF\x02\x01") or data[18:20] != b"\x3e\x00":
        raise ValueError("expected an x86-64 Linux library")
    for symbol in (b"vkGetUnifiedMemoryFactsPENGVIN", b"vkBindUnifiedMemoryPENGVIN",
                   b"vkCreateShadowPairPENGVIN"):
        if symbol + b"\0" not in data:
            raise ValueError(f"driver lacks {symbol.decode()}, use PengVIn's patched Mesa")
    dest = root / "driver"
    dest.mkdir(mode=0o700, parents=True, exist_ok=True)
    if dest.resolve() == library.resolve().parent:
        raise ValueError("choose the original Mesa install as the source")
    icd["library_path"] = str(dest / library.name)
    files = {library.name: data, "radeon.json": json.dumps(doc, indent=2).encode()}
    checks = "".join(f"{hashlib.sha256(content).hexdigest()}  {name}\n"
                     for name, content in files.items())
    files["SHA256SUMS"] = checks.encode()
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        for name, content in files.items():
            (Path(tmp) / name).write_bytes(content)
        for name in files:
            os.replace(Path(tmp) / name, dest / name)


if __name__ == "__main__":
    try:
        install(Path(sys.argv[1]), Path(sys.argv[2]))
    except (ValueError, OSError, KeyError, TypeError) as exc:
        sys.exit(f"Cannot install patched RADV: {exc}")
