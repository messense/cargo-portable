#!/usr/bin/env python3
"""Refresh the vendored Darwin metadata in crates/cross-sysroot/data from a Zig release.

The zig binary is never run; only two files from its lib/ directory are copied.
The tarball must match UPSTREAM_SHA256 in build-header-pack.py, from any of
ZIG_MIRRORS or ziglang.org.
"""

import argparse
from importlib import import_module
import io
from pathlib import Path
import sys
import tarfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sources import ROOT, fetch_any, zig_urls


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="Zig version with a pinned sha256")
    version = parser.parse_args().version
    pin = import_module("build-header-pack").UPSTREAM_SHA256.get(version)
    if not pin:
        parser.error(f"no pinned zig sha256 for {version} in build-header-pack.py UPSTREAM_SHA256")
    data = ROOT / "crates/cross-sysroot/data"
    with tarfile.open(fileobj=io.BytesIO(fetch_any(zig_urls(version), pin["zig"])), mode="r:xz") as zig:
        prefix = f"zig-x86_64-linux-{version}/lib/libc/darwin/"
        files = {name: zig.extractfile(prefix + name).read() for name in ("libSystem.tbd", "SDKSettings.json")}
    for name, contents in files.items():
        (data / name).write_bytes(contents)
    print(f"updated {data} from zig {version}; update the version in {data / 'LICENSES'}")


if __name__ == "__main__":
    main()
