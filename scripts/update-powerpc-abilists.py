#!/usr/bin/env python3
"""Extract big-endian PowerPC glibc ABI data from zig 0.16.0.

zig 0.17 dropped powerpc-linux-gnueabi[hf] because it enforces IEEE long
double, while glibc uses IBM double-double there, as clang does by default.
This keeps the powerpc-linux-gnueabihf and powerpc64-linux-gnu entries of zig 0.16.0's
lib/libc/glibc/abilists, in the same format, so cross-sysroot reads it like
the main file. The zig binary is never run.

usage: scripts/update-powerpc-abilists.py
Writes crates/cross-sysroot/data/powerpc*.abilists. Honors ZIG_MIRRORS, and
verifies Zig against UPSTREAM_SHA256 in scripts/build-header-pack.py.
Use glibc's own ABI lists to separate 32-bit hard and soft float.
"""

import importlib.util
import io
import os
import tarfile

ZIG_VERSION = "0.16.0"
GLIBC_VERSION = "2.43"
GLIBC_SHA256 = "d9c86c6b5dbddb43a3e08270c5844fc5177d19442cf5b8df4be7c07cd5fa3831"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class Reader:
    def __init__(self, data):
        self.data, self.i = data, 0

    def take(self, n):
        self.i += n
        return self.data[self.i - n : self.i]

    def u8(self):
        return self.take(1)[0]

    def cstr(self):
        end = self.data.index(0, self.i)
        s = self.data[self.i : end]
        self.i = end + 1
        return s

    def leb(self):
        value = shift = 0
        while True:
            b = self.u8()
            value |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                return value


def leb(value):
    out = bytearray()
    while True:
        b, value = value & 0x7F, value >> 7
        out.append(b | (0x80 if value else 0))
        if not value:
            return bytes(out)


def soft_float_only(pack):
    # Zig merges the two PowerPC32 libc lists. Neither functions nor data
    # from nofpu alone are available on Rust's hard-float target.
    base = f"glibc-{GLIBC_VERSION}"
    tarball = pack.fetch_any([f"https://ftp.gnu.org/gnu/glibc/{base}.tar.xz"], GLIBC_SHA256)
    with tarfile.open(fileobj=io.BytesIO(tarball), mode="r:xz") as glibc:
        def symbols(abi):
            path = f"{base}/sysdeps/unix/sysv/linux/powerpc/powerpc32/{abi}/libc.abilist"
            return {line.split()[1] for line in glibc.extractfile(path)}

        return symbols("nofpu") - symbols("fpu")


def extract(data, target, excluded):
    """The abilists file reduced to one target: a symbol's inclusions that
    name it, and only symbols with at least one."""
    r = Reader(data)
    out = bytearray()
    nlibs = r.u8()
    out.append(nlibs)
    libs = [r.cstr() for _ in range(nlibs)]
    for lib in libs:
        out += lib + b"\0"
    nversions = r.u8()
    out.append(nversions)
    out += r.take(3 * nversions)
    targets = [r.cstr().decode() for _ in range(r.u8())]
    ti = targets.index(target)
    out.append(1)
    out += target.encode() + b"\0"
    for is_object in (False, True):
        kept = []
        name, group = None, []
        for _ in range(int.from_bytes(r.take(2), "little")):
            if name is None:
                name, group = r.cstr(), []
            mask = r.leb()
            size = r.leb() if is_object else None
            lib = r.u8()
            versions = []
            while True:
                b = r.u8()
                versions.append(b & 0x7F)
                if b & 0x80:
                    break
            if mask >> ti & 1 and not (libs[lib & 0x7F] == b"c" and name in excluded):
                group.append((size, lib & 0x7F, versions))
            if not lib & 0x80:
                continue
            for i, (size, lib, versions) in enumerate(group):
                entry = bytearray(name + b"\0" if i == 0 else b"")
                entry += leb(1)
                if is_object:
                    entry += leb(size)
                entry.append(lib | (0x80 if i == len(group) - 1 else 0))
                entry += bytes(v | (0x80 if j == len(versions) - 1 else 0) for j, v in enumerate(versions))
                kept.append(bytes(entry))
            name = None
        out += len(kept).to_bytes(2, "little")
        out += b"".join(kept)
    # An empty list of TLS symbols, which zig does not read either.
    if data[r.i :] != b"\0\0":
        raise SystemExit("error: unexpected data after the object symbols in abilists")
    return bytes(out + data[r.i :])


def main():
    spec = importlib.util.spec_from_file_location("pack", os.path.join(ROOT, "scripts", "build-header-pack.py"))
    pack = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(pack)
    tarball = pack.fetch_any(pack.zig_urls(ZIG_VERSION), pack.UPSTREAM_SHA256[ZIG_VERSION]["zig"])
    with tarfile.open(fileobj=io.BytesIO(tarball), mode="r:xz") as zig:
        member = next(m for m in zig if m.name.endswith("/lib/libc/glibc/abilists"))
        data = zig.extractfile(member).read()
    for target in ("powerpc-linux-gnueabihf", "powerpc64-linux-gnu"):
        arch = target.split("-")[0]
        excluded = soft_float_only(pack) if arch == "powerpc" else set()
        out = os.path.join(ROOT, "crates", "cross-sysroot", "data", f"{arch}.abilists")
        with open(out, "wb") as f:
            f.write(extract(data, target, excluded))
        print(f"wrote {out} from zig {ZIG_VERSION}")


if __name__ == "__main__":
    main()
