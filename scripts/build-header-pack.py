#!/usr/bin/env python3
"""Build the cross-sysroot header pack from a pinned zig release.

The pack holds the C headers for Linux (glibc and musl, every arch), macOS
and mingw, the libc++/libc++abi sources and the lists of files zig compiles
for them, and the upstream licenses. The zig binary is never run: only files
from its lib/ directory, and src/libs/libcxx.zig from its source, are read.

usage: scripts/build-header-pack.py <zig version> <output dir>
writes <output dir>/cross-sysroot-data-<zig version>.tar.xz and prints its sha256
"""

import hashlib
import io
import lzma
import os
import re
import sys
import tarfile
import urllib.request

ZIG_URL = "https://ziglang.org/download/{v}/zig-x86_64-linux-{v}.tar.xz"
LIBCXX_ZIG_URL = "https://codeberg.org/ziglang/zig/raw/tag/{v}/src/libs/libcxx.zig"

# Header dirs from lib/libc/include that cargo-portable can use.
OS_PATTERN = re.compile(r"^(any|generic|[a-z0-9_]+)-(linux|darwin|windows)-[a-z0-9_]+$|^generic-(glibc|musl)$")

LICENSES = {
    "glibc.txt": "libc/glibc/LICENSES",
    "musl.txt": "libc/musl/COPYRIGHT",
    "mingw-w64.txt": "libc/mingw/COPYING",
    "libcxx.txt": "libcxx/LICENSE.TXT",
    "libcxxabi.txt": "libcxxabi/LICENSE.TXT",
    "zig.txt": "../LICENSE",
}

NOTICE = """\
This pack is built from zig {v}'s lib/ directory by scripts/build-header-pack.py
in https://github.com/messense/cargo-portable. Each part keeps its upstream
license, in the licenses/ directory:

  include/*-linux-gnu, generic-glibc, *-linux-any   glibc (LGPL-2.1+ with exceptions) and Linux UAPI headers (GPL-2.0 WITH Linux-syscall-note)
  include/*-linux-musl, generic-musl                musl (MIT)
  include/any-windows-any                           mingw-w64 (public domain, ZPL and others; see mingw-w64.txt)
  include/any-darwin-any                            Apple (APSL-2.0 and BSD; see the headers)
  libcxx, libcxxabi                                 LLVM (Apache-2.0 WITH LLVM-exception)
"""


def fetch(url):
    print(f"downloading {url}", file=sys.stderr)
    with urllib.request.urlopen(url) as r:
        return r.read()


def zig_files(src, name):
    body = re.search(r"const %s = \[_\]\[\]const u8\{(.*?)\n\};" % name, src, re.S).group(1)
    # Commented-out entries are files zig skips.
    lines = [l for l in body.splitlines() if not l.strip().startswith("//")]
    return re.findall(r'"([^"]+)"', "\n".join(lines))


def main():
    version, out_dir = sys.argv[1], sys.argv[2]
    zig = tarfile.open(fileobj=io.BytesIO(fetch(ZIG_URL.format(v=version))), mode="r:xz")
    libcxx_zig = fetch(LIBCXX_ZIG_URL.format(v=version)).decode()

    lists = {
        "libcxx-files.txt": zig_files(libcxx_zig, "libcxx_base_files") + zig_files(libcxx_zig, "libcxx_thread_files"),
        "libcxxabi-files.txt": zig_files(libcxx_zig, "libcxxabi_files"),
    }

    members = {}
    prefix = f"zig-x86_64-linux-{version}/lib/"
    for m in zig.getmembers():
        if not m.isfile():
            continue
        name = m.name
        if name == f"zig-x86_64-linux-{version}/LICENSE":
            rel = "../LICENSE"
        elif name.startswith(prefix):
            rel = name[len(prefix):]
        else:
            continue
        parts = rel.split("/")
        keep = None
        if parts[:2] == ["libc", "include"] and OS_PATTERN.match(parts[2]):
            keep = "include/" + "/".join(parts[2:])
        elif parts[0] == "libcxx" and parts[1] in ("include", "src", "libc"):
            keep = rel
        elif parts[0] == "libcxxabi" and parts[1] in ("include", "src"):
            keep = rel
        for dest, src in LICENSES.items():
            if rel == src:
                keep = "licenses/" + dest
        if keep:
            members[keep] = zig.extractfile(m).read()

    for f in lists["libcxx-files.txt"]:
        assert f"libcxx/{f}" in members, f
    for f in lists["libcxxabi-files.txt"]:
        assert f"libcxxabi/{f}" in members, f
    for name, files in lists.items():
        members[name] = ("\n".join(files) + "\n").encode()
    members["NOTICE"] = NOTICE.format(v=version).encode()
    members["VERSION"] = f"zig-{version}\n".encode()

    os.makedirs(out_dir, exist_ok=True)
    path = os.path.join(out_dir, f"cross-sysroot-data-{version}.tar.xz")
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as t:
        for name in sorted(members):
            info = tarfile.TarInfo(name)
            info.size, info.mode, info.mtime = len(members[name]), 0o644, 0
            t.addfile(info, io.BytesIO(members[name]))
    data = lzma.compress(raw.getvalue(), format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64, preset=9 | lzma.PRESET_EXTREME)
    with open(path, "wb") as f:
        f.write(data)
    print(f"{path}: {len(members)} files, {len(data)} bytes")
    print(hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    main()
