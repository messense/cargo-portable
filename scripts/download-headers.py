"""Stage the two checksum-pinned C header packs for release builds."""

import hashlib
from pathlib import Path
import re
import subprocess


data = Path("crates/cross-sysroot/src/data.rs").read_text(encoding="utf-8")
version = re.search(r'pub const PACK_VERSION: &str = "(\d{4}-\d{2}-\d{2})";', data)[1]
pins = dict(re.findall(r'"(\w+)",\s*"([0-9a-f]{64})"', data))
dest = Path(".cache/headers")
dest.mkdir(parents=True, exist_ok=True)
for part in ("linux", "darwin"):
    asset = f"cross-sysroot-data-{version}-{part}.tar.xz"
    archive = subprocess.check_output([
        "gh", "release", "download", f"data-{version}", "--repo", "messense/cargo-portable",
        "--pattern", asset, "--output", "-",
    ])
    if hashlib.sha256(archive).hexdigest() != pins[part]:
        raise SystemExit(f"SHA-256 mismatch for {asset}")
    (dest / f"{part}.tar.xz").write_bytes(archive)
