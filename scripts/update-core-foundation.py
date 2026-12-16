#!/usr/bin/env python3
"""Generate the macOS CoreFoundation link stub from Servo's MIT-licensed bindings."""

import hashlib
import io
from pathlib import Path
import re
import tarfile
import urllib.request

CRATE = "core-foundation-sys-0.8.7"
SHA256 = "773648b94d0e5d620f64f280777445740e61fe701025087ec8b57f45c791888b"
DATA = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data"

url = f"https://static.crates.io/crates/core-foundation-sys/{CRATE}.crate"
with urllib.request.urlopen(url, timeout=30) as response:
    data = response.read()
if hashlib.sha256(data).hexdigest() != SHA256:
    raise SystemExit(f"unexpected checksum for {CRATE}")

symbols = set()
with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
    for member in archive:
        if not member.name.endswith(".rs"):
            continue
        source = archive.extractfile(member).read().decode()
        # Only foreign declarations, not Rust constants, helpers or commented APIs.
        for block in re.findall(r'^extern "C" \{\n(.*?)^\}', source, re.M | re.S):
            symbols.update(re.findall(r"^    pub (?:fn|static) (k?CF\w+)", block, re.M))
    license_text = archive.extractfile(f"{CRATE}/LICENSE-MIT").read()

stub = """--- !tapi-tbd
tbd-version: 4
targets: [ x86_64-macos, arm64-macos ]
install-name: '/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation'
exports:
  - targets: [ x86_64-macos, arm64-macos ]
    symbols: [ """ + ",\n               ".join("_" + name for name in sorted(symbols)) + " ]\n...\n"
(DATA / "CoreFoundation.tbd").write_bytes(stub.encode())
(DATA / "CoreFoundation.LICENSE-MIT").write_bytes(license_text)
print(f"Generated {len(symbols)} CoreFoundation symbols from {CRATE}")
