#!/usr/bin/env python3
"""Build the cross-sysroot header pack from a pinned zig release.

The pack holds the C headers for Linux (glibc and musl, every arch), macOS
and mingw, mingw-w64's import library definitions (.def files, preprocessed
per arch), the libc++/libc++abi sources and the lists of files zig compiles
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
  include/any-windows-any, mingw                    mingw-w64 (public domain, ZPL and others; see mingw-w64.txt)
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


# mingw-w64 import library definitions: lib<arch>/ for one arch, lib-common/
# preprocessed for each. The C runtimes are left out: rust-mingw ships the
# one each Rust target links.
MINGW_ARCHES = {
    "x86_64": ("lib64", {"__x86_64__": 1, "__SIZEOF_LONG_DOUBLE__": 16, "__SIZEOF_DOUBLE__": 8}),
    "aarch64": ("libarm64", {"__aarch64__": 1, "__SIZEOF_LONG_DOUBLE__": 8, "__SIZEOF_DOUBLE__": 8}),
}
MINGW_CRT = re.compile(r"^(ucrtbase|vcruntime|api-ms-win-crt-|msvcr|msvcp|crtdll|ntdllcrt)", re.I)


def preprocess_def(text, includes, defines):
    """The C preprocessor subset mingw-w64's .def.in files use: #include of
    def-include/, object and one-argument macros, #if/#ifdef/#ifndef/#else."""
    macros = dict(defines)  # name -> int value, or (param, body) for F(x)
    out, stack = [], []  # stack of (active, taken) per #if

    def cond(expr):
        expr = re.sub(r"defined\s*\(?\s*(\w+)\s*\)?", lambda m: " 1 " if m.group(1) in macros else " 0 ", expr)
        expr = expr.replace("&&", " and ").replace("||", " or ")
        expr = re.sub(r"!(?!=)", " not ", expr)
        expr = re.sub(r"\b[A-Za-z_]\w*\b", lambda m: m.group(0) if m.group(0) in ("and", "or", "not")
                      else str(macros.get(m.group(0), 0) if not isinstance(macros.get(m.group(0)), tuple) else 1), expr)
        assert re.fullmatch(r"(\s|\d|[()=<>!]|and|or|not)*", expr), expr
        return bool(eval(expr, {"__builtins__": {}}))

    def expand(line):
        while True:
            new = re.sub(r"\b(\w+)\(([^()]*)\)", lambda m: (
                macros[m.group(1)][1].replace(macros[m.group(1)][0], m.group(2))
                if isinstance(macros.get(m.group(1)), tuple) else m.group(0)), line)
            if new == line:
                return line
            line = new

    def run(text):
        for line in text.splitlines():
            s = line.strip()
            active = all(a for a, _ in stack)
            d = re.match(r"#\s*(\w+)\s*(.*)", s)
            if d:
                kw, rest = d.group(1), d.group(2).split("//")[0].strip()
                name = re.match(r"\w*", rest).group(0)
                if kw in ("if", "ifdef", "ifndef"):
                    v = cond(rest) if kw == "if" else (name in macros) == (kw == "ifdef")
                    stack.append((active and v, v))
                elif kw == "elif":
                    _, taken = stack.pop()
                    v = not taken and cond(rest)
                    stack.append((all(a for a, _ in stack) and v, taken or v))
                elif kw == "else":
                    _, taken = stack.pop()
                    stack.append((all(a for a, _ in stack) and not taken, True))
                elif kw == "endif":
                    stack.pop()
                elif not active:
                    pass
                elif kw == "include":
                    run(includes[rest.strip('"<>')])
                elif kw == "define":
                    m = re.match(r"(\w+)(?:\((\w+)\))?\s*(.*)", rest)
                    if m.group(2):
                        macros[m.group(1)] = (m.group(2), m.group(3))
                    else:
                        macros[m.group(1)] = int(m.group(3)) if m.group(3).isdigit() else 1
                elif kw == "undef":
                    macros.pop(name, None)
                elif kw == "error":
                    raise ValueError(rest)
            elif active and s and not s.startswith("//"):
                out.append(expand(line).rstrip())
    run(text)
    assert not stack
    return "\n".join(out) + "\n"


def mingw_defs(files):
    """files maps paths under lib/libc/mingw/ to their contents."""
    includes = {p.split("/", 1)[1]: t for p, t in files.items() if p.startswith("def-include/")}
    defs = {}
    for arch, (arch_dir, defines) in MINGW_ARCHES.items():
        chosen = {}
        # The arch's own directory wins over lib-common.
        for d in ("lib-common", arch_dir):
            for p, t in files.items():
                dirname, _, base = p.rpartition("/")
                m = re.fullmatch(r"(.+)\.def(\.in)?", base)
                if dirname != d or not m or MINGW_CRT.match(m.group(1)):
                    continue
                if "crt-aliases" in t or "-common.def.in" in t:
                    continue
                chosen[m.group(1).lower()] = t
        for name, t in chosen.items():
            defs[f"mingw/{arch}/{name}.def"] = preprocess_def(t, includes, defines).encode()
    return defs


def main():
    version, out_dir = sys.argv[1], sys.argv[2]
    zig = tarfile.open(fileobj=io.BytesIO(fetch(ZIG_URL.format(v=version))), mode="r:xz")
    libcxx_zig = fetch(LIBCXX_ZIG_URL.format(v=version)).decode()

    lists = {
        "libcxx-files.txt": zig_files(libcxx_zig, "libcxx_base_files") + zig_files(libcxx_zig, "libcxx_thread_files"),
        "libcxxabi-files.txt": zig_files(libcxx_zig, "libcxxabi_files"),
    }

    members = {}
    mingw = {}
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
        if parts[:2] == ["libc", "mingw"] and parts[2] in ("def-include", "lib-common", *(d for d, _ in MINGW_ARCHES.values())):
            mingw["/".join(parts[2:])] = zig.extractfile(m).read().decode()
        elif parts[:2] == ["libc", "include"] and OS_PATTERN.match(parts[2]):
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
    members.update(mingw_defs(mingw))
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
