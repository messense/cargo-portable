"""Generate the Braich 151059 ABI from source only. No guest binaries required.

python3 -I scripts/illumos-arm64.py [--archive gate.tar.gz] [--pack YYYYMMDD DIR]
Without --pack, regenerate the checked-in link stub inventory.
"""

import argparse
import hashlib
import io
from pathlib import Path
import re
import runpy
import tarfile
import urllib.request

REV = "1ba5fbc24a02c87b2b4d3e8d635d5af58338826e"
URL = f"https://codeload.github.com/richlowe/illumos-gate/tar.gz/{REV}"
SHA256 = "a2756a93c21b37ad356aff17ee91a852fb5b48a18f42bb359119d06c67e84fe7"
PART = "illumos-arm64"
MAPS = {
    "libc.so.1": "lib/libc/port",
    "libm.so.0": "lib/libm_aarch64/src",
    "libsocket.so.1": "lib/libsocket/common",
    "libnsl.so.1": "lib/libnsl/common",
    "libresolv.so.2": "lib/libresolv2/common",
    "librt.so.1": "lib/librt/common",
    "libpthread.so.1": "lib/libpthread/common",
    "libdl.so.1": "cmd/sgs/libdl/common",
    "libumem.so.1": "lib/libumem/common",
    "libsendfile.so.1": "lib/libsendfile/common",
    "liblgrp.so.1": "lib/liblgrp/common",
    "libkstat.so.1": "lib/libkstat/common",
    "libxnet.so.1": "lib/libxnet/common",
}


def source(archive=None):
    if archive:
        data = Path(archive).read_bytes()
    else:
        with urllib.request.urlopen(URL, timeout=120) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError(f"invalid SHA-256 for {URL}")
    root = f"illumos-gate-{REV}/usr/src/"
    wanted = {f"{directory}/mapfile-vers" for directory in MAPS.values()}
    wanted.update(["OPENSOLARIS.LICENSE", "pkg/manifests/system-header.p5m",
                   "pkg/manifests/system-library-math.p5m"])
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        for member in tar:
            name = member.name.removeprefix(root)
            if name in wanted or (name.startswith(("head/", "uts/common/", "uts/aarch64/"))
                                  and name.endswith((".h", "/Makefile")) and member.isfile()):
                files[name] = tar.extractfile(member).read()
    return files


def headers(version, archive=None):
    files = source(archive)
    # Use public package paths only. The ARM port also installs new machine
    # headers not yet listed in the shared system-header manifest.
    part = {f"licenses/{PART}.txt": files["OPENSOLARIS.LICENSE"]}
    prefix = f"include/{PART}/"
    for package in ("system-header", "system-library-math"):
        manifest = files[f"pkg/manifests/{package}.p5m"].decode()
        for path in re.findall(r"^file\s+path=usr/include/(\S+)", manifest, re.M):
            for base in ("head", "uts/common"):
                if f"{base}/{path}" in files:
                    part[prefix + path] = files[f"{base}/{path}"]
                    break
        for path, target in re.findall(r"^link path=usr/include/(iso/\S+) target=\.\./(\S+)", manifest, re.M):
            part[prefix + path] = files["head/" + target]
    for directory in ("asm", "sys"):
        base = f"uts/aarch64/{directory}/"
        makefile = files[base + "Makefile"].decode().replace("\\\n", " ")
        for name in re.search(r"^HDRS\s*=(.*)$", makefile, re.M)[1].split():
            part[prefix + directory + "/" + name] = files[base + name]
    part[f"parts/{PART}"] = f"""data-{version}
ARM64 illumos C headers from {URL}
usr/src/head and usr/src/uts (common and aarch64), selected by
scripts/illumos-arm64.py in https://github.com/messense/cargo-portable.
Files retain their original notices. See licenses/{PART}.txt for CDDL 1.0
and the individual headers for other terms.
""".encode()
    return part


def active_lines(text):
    """Evaluate the pinned mapfiles' LP64 ARM conditionals before parsing symbols."""
    defined = {"_arm", "_ELF64"}
    active = True
    stack = []
    for line in text.splitlines():
        line = line.partition("#")[0].strip()
        if not line.startswith("$"):
            if active and line:
                yield line
            continue
        op, _, arg = line.partition(" ")
        if op == "$if":
            stack.append((active, False))
        if op in ("$if", "$elif", "$else"):
            parent, taken = stack[-1]
            matches = op == "$else" or any(
                all((term.lstrip("!") in defined) != term.startswith("!")
                    for term in group.split(" && ")) for group in arg.split(" || "))
            active = parent and not taken and matches
            stack[-1] = (parent, taken or matches)
        elif op == "$endif":
            active, _ = stack.pop()
        elif op == "$add":
            if active:
                defined.add(arg)
        elif op != "$mapfile_version" and (active or op != "$error"):
            raise ValueError(line)
    if stack:
        raise ValueError("unterminated mapfile conditional")


def exports(text):
    symbols = {}
    public = False
    declaration = ""
    for line in active_lines(text):
        if not declaration:
            if line.startswith(("SYMBOL_VERSION ", "}")) or line.endswith(":"):
                public = line in ("global:", "protected:")
                continue
            if not public:
                continue
        declaration += " " + line
        if not line.endswith(";") or declaration.count("{") != declaration.count("}"):
            continue
        name = re.match(r"\s*([\w.]+)", declaration)[1]
        size = re.search(r"\bSIZE\s*=\s*(addrsize(?:\[(\d+)\])?|0x[\da-fA-F]+|\d+);", declaration)
        if size and size[1].startswith("addrsize"):
            value = 8 * int(size[2] or 1)
        elif size:
            value = int(size[1], 0)
        elif re.search(r"TYPE\s*=\s*(OBJECT|DATA)\b", declaration, re.I):
            raise ValueError(declaration)
        else:
            value = None
        # Skip version definitions such as SUNW_1.1.
        if "." not in name:
            symbols[name] = value
        declaration = ""
    if declaration or not symbols:
        raise ValueError(f"incomplete mapfile: {declaration}")
    return symbols


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive")
    parser.add_argument("--pack", nargs=2, metavar=("YYYYMMDD", "DIR"))
    args = parser.parse_args()
    if args.pack:
        version, directory = args.pack
        builder = runpy.run_path(str(Path(__file__).with_name("build-header-pack.py")))
        builder["write_parts"](version, directory, {PART: headers(version, args.archive)})
        return
    files = source(args.archive)
    lines = [f"# Generated by scripts/illumos-arm64.py from {URL}",
             "# LP64 ARM mapfile exports: [soname], then name and optional object size."]
    for soname, directory in MAPS.items():
        symbols = exports(files[directory + "/mapfile-vers"].decode())
        lines.append(f"[{soname}]")
        for name, size in sorted(symbols.items()):
            lines.append(name if size is None else f"{name} {size}")
    out = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data/illumos-arm64.symbols"
    out.write_bytes(("\n".join(lines) + "\n").encode())


if __name__ == "__main__":
    main()
