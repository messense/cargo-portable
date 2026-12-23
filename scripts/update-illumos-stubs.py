#!/usr/bin/env python3
"""Generate crates/cross-sysroot/data/illumos.symbols from the illumos
project's sysroot archive: the functions and objects (with their sizes)
each amd64 library exports, plus the SPARC libc differences from illumos-gate.

usage: scripts/update-illumos-stubs.py
"""

import gzip
import hashlib
import io
from pathlib import Path
import re
import struct
import tarfile
import urllib.request

# The sysroot Rust's own CI builds the illumos standard library against.
VERSION = "20210501-e0b4275f34-v0"
URL = f"https://github.com/illumos/sysroot/releases/download/{VERSION}/illumos-sysroot-i386-{VERSION}.tar.gz"
SHA256 = "28d8f4f6d84331ff1e99ac3d68b917cf8174897a5c00171c5e493253eb1587f6"
MAP_URL = ("https://raw.githubusercontent.com/illumos/illumos-gate/"
           "e0b4275f346eda86b39157cd7dd3cc889a1f6988/usr/src/lib/libc/port/mapfile-vers")
MAP_SHA256 = "5991dc5d376e2a42ed846658f74c798b42d2c06a7d51692d9b04f674cbcc8eca"

# The libraries rustc links on illumos and Solaris, and others C build
# scripts commonly ask for. libgcc_s comes from the GCC unwinder ABI instead.
LIBS = [
    "libc.so.1", "libm.so.2", "libsocket.so.1", "libnsl.so.1", "libresolv.so.2",
    "librt.so.1", "libposix4.so.1", "libpthread.so.1", "libdl.so.1", "libumem.so.1",
    "libsendfile.so.1", "liblgrp.so.1", "libkstat.so.1", "libxnet.so.1", "libssp.so.0",
]

OUT = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data/illumos.symbols"

SHT_DYNSYM, SHT_VERDEF, SHT_VERSYM = 11, 0x6FFFFFFD, 0x6FFFFFFF
STT_OBJECT, STT_FUNC = 1, 2
SHN_UNDEF = 0


def cstr(b, off):
    return b[off:b.index(b"\0", off)].decode()


def exports(b):
    """(name, size or None for functions) of each global dynamic symbol of
    the little-endian ELF64 shared object `b`."""
    assert b[:6] == b"\x7fELF\x02\x01", "not a little-endian ELF64 object"
    shoff, = struct.unpack_from("<Q", b, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", b, 0x3A)
    secs = [struct.unpack_from("<IIQQQQIIQQ", b, shoff + i * shentsize) for i in range(shnum)]
    by_type = {s[1]: s for s in secs}
    dynsym, verdef, versym = by_type[SHT_DYNSYM], by_type[SHT_VERDEF], by_type[SHT_VERSYM]

    versions = {}
    strtab = secs[verdef[6]][4]
    off = verdef[4]
    for _ in range(verdef[7]):
        _, _, ndx, _, _, aux, nxt = struct.unpack_from("<HHHHIII", b, off)
        versions[ndx] = cstr(b, strtab + struct.unpack_from("<I", b, off + aux)[0])
        off += nxt

    strtab = secs[dynsym[6]][4]
    out = []
    for i in range(dynsym[5] // 24):
        name, info, _, shndx, _, size = struct.unpack_from("<IBBHQQ", b, dynsym[4] + i * 24)
        bind, kind = info >> 4, info & 0xF
        ndx, = struct.unpack_from("<H", b, versym[4] + 2 * i)
        version = versions.get(ndx & 0x7FFF, "")
        name = cstr(b, strtab + name)
        # Index 1 is the library's own name: _DYNAMIC, _etext and the like.
        # Each version also defines an absolute symbol of its name. Filters
        # define their functions as absolute symbols, too.
        if (
            bind not in (1, 2)
            or kind not in (STT_OBJECT, STT_FUNC)
            or shndx == SHN_UNDEF
            or ndx & 0x7FFF <= 1
            or name == version
        ):
            continue
        out.append((name, size if kind == STT_OBJECT else None))
    return sorted(set(out))


def fetch(url, sha256):
    with urllib.request.urlopen(url, timeout=60) as r:
        data = r.read()
    got = hashlib.sha256(data).hexdigest()
    if got != sha256:
        raise SystemExit(f"{url} has sha256 {got}, expected {sha256}")
    return data


def sparc_libc(amd64):
    # Only the standalone ISA conditionals in this pinned map differ between
    # LP64 targets. The loader filters export the same names on both.
    source = fetch(MAP_URL, MAP_SHA256).decode()
    excluded = set()
    sparc = {}
    depth = 0
    arch = None
    for directive, block in re.findall(r"^\$(\w+[^\n]*)\n(.*?)(?=^\$|\Z)", source, re.M | re.S):
        if directive == "endif":
            depth -= 1
            continue
        if directive.startswith("if "):
            depth += 1
            arch = directive[3:]
        elif directive == "else" and arch == "_x86":
            arch = "_sparc"
        else:
            continue
        if depth != 1 or arch not in ("_sparc", "sparcv9", "amd64", "_x86", "!_sparc"):
            continue
        # Nested _x86 branches only describe 32-bit stdio objects. Read
        # each top-level declaration up to the next symbol, not its ASSERTs.
        for name, attrs in re.findall(r"^\t(\w+)\b(.*?)(?=^\t\w|\Z)", block, re.M | re.S):
            if arch in ("amd64", "_x86", "!_sparc"):
                excluded.add(name)
            elif size := re.search(r"SIZE = addrsize\[(\d+)\];", attrs):
                sparc[name] = 8 * int(size[1])
            else:
                size = re.search(r"SIZE = (\d+);", attrs)
                sparc[name] = int(size[1]) if size else None
    common = {name: size for name, size in amd64 if name not in excluded}
    return set((common | sparc).items())


def main():
    data = fetch(URL, SHA256)
    lines = [
        f"# The dynamic symbols of the illumos sysroot {VERSION}'s amd64 libraries,",
        "# generated by scripts/update-illumos-stubs.py: [soname], then each",
        "# function's name, and each object's name and size. ISA-specific entries",
        "# are prefixed with amd64: or sparcv9: based on libc/port/mapfile-vers.",
    ]
    with tarfile.open(fileobj=io.BytesIO(gzip.decompress(data))) as t:
        for lib in LIBS:
            for d in ("lib/amd64", "usr/lib/amd64"):
                try:
                    member = t.getmember(f"{d}/{lib}")
                except KeyError:
                    continue
                syms = exports(t.extractfile(member).read())
                break
            else:
                raise SystemExit(f"{lib} is not in the sysroot")
            lines.append(f"[{lib}]")
            amd64 = set(syms)
            sparc = sparc_libc(syms) if lib == "libc.so.1" else amd64
            for item in sorted(amd64 | sparc, key=lambda pair: (pair[0], pair[1] or 0)):
                prefix = "sparcv9:" if item not in amd64 else "amd64:" if item not in sparc else ""
                n, s = item
                lines.append(prefix + (n if s is None else f"{n} {s}"))
    OUT.write_bytes(("\n".join(lines) + "\n").encode())
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
