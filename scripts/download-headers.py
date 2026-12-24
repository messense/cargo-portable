"""Stage the two checksum-pinned C header packs for release builds."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sources import read_data_rs

_, version, pins = read_data_rs()
local = os.environ.get("CARGO_PORTABLE_DATA")
dest = Path(".cache/headers")
dest.mkdir(parents=True, exist_ok=True)
for part in ("linux", "darwin"):
    asset = f"cross-sysroot-data-{version}-{part}.tar.xz"
    if local:
        archive = (Path(local) / asset).read_bytes()
    else:
        archive = subprocess.check_output([
            "gh", "release", "download", f"data-{version}", "--repo", "messense/cargo-portable",
            "--pattern", asset, "--output", "-",
        ])
    if hashlib.sha256(archive).hexdigest() != pins[part]:
        raise SystemExit(f"SHA-256 mismatch for {asset}")
    (dest / f"{part}.tar.xz").write_bytes(archive)
