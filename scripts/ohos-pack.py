"""Build the OpenHarmony part from public sources, never an SDK or device image."""

import hashlib
import json
from pathlib import Path
import re
import subprocess
import tarfile
import urllib.request


ARCHES = ("aarch64", "arm", "loongarch64", "x86_64")
MUSL = "07fa503bf652dcaad71e88c9c2bcb93bdc56efc2"
API = "584e2d9bfe1246abf182395ab69e4dd297f75c20"
UNWIND = "20.1.8"


def source(url, paths, digest, local=None):
    """Hash the selected files, independent of GitHub's tar compression."""
    files = {}
    if local:
        for path in Path(local).rglob("*"):
            name = path.relative_to(local).as_posix()
            if name.startswith(paths) and path.is_file():
                files[name] = path.read_bytes()
    else:
        with urllib.request.urlopen(url, timeout=120) as response, tarfile.open(
            fileobj=response, mode="r|*"
        ) as archive:
            for item in archive:
                name = item.name.partition("/")[2]
                if name.startswith(paths) and item.isfile():
                    files[name] = archive.extractfile(item).read()
    h = hashlib.sha256()
    for name, data in sorted(files.items()):
        h.update(name.encode() + b"\0" + hashlib.sha256(data).digest())
    if h.hexdigest() != digest:
        raise ValueError(f"{url}: selected source digest {h.hexdigest()}, expected {digest}")
    return files


def exports(api, arm):
    # The public NDK map includes ARM EABI and 32-bit time redirects on all
    # architectures. The group IPC extensions are not in the API 26 runtime.
    word = 4 if arm else 8
    sizes = dict.fromkeys("daylight getdate_err opterr optind optopt optreset signgam".split(), 4)
    sizes.update(dict.fromkeys("__progname __stack_chk_guard environ optarg stderr stdin stdout timezone".split(), word))
    sizes.update(_ns_flagdata=16 * 8, in6addr_any=16, in6addr_loopback=16, tzname=2 * word)
    lines = []
    for entry in json.loads(api):
        name = entry["name"]
        if name.startswith(("group_sem_", "group_shm_")):
            continue
        if not arm and (name.startswith("__aeabi_") or name == "__gnu_Unwind_Find_exidx"
                        or name.startswith("__") and name.endswith(("64", "64_r"))):
            continue
        size = sizes.pop(name) if entry.get("type") == "variable" else 0
        lines.append(f"{name} {size}\n")
    if sizes:
        raise ValueError(f"missing data symbols: {sizes}")
    return "".join(sorted(lines)).encode()


def ohos_part(version, linux, local=None):
    def directory(name):
        return Path(local) / name if local else None

    musl = source(
        f"https://codeload.github.com/openharmony/third_party_musl/tar.gz/{MUSL}",
        ("COPYRIGHT", "tools/mkalltypes.sed", "include/", "src/include/", "src/internal/libc.h",
         "porting/linux/user/include/fortify/", "crt/crt1.c", "crt/Scrt1.c", "arch/generic/",
         *(f"arch/{a}/" for a in ARCHES), *(f"crt/{a}/" for a in ARCHES)),
        "50a46064e03d0ca53cee400aeae7b84ebbfc0b723de7f38b5d6183c8ef82b869", directory("third_party_musl"),
    )
    public = source(
        f"https://codeload.github.com/openharmony/interface_sdk_c/tar.gz/{API}",
        ("LICENSE", "third_party/musl/COPYRIGHT", "third_party/musl/ndk_musl_include/",
         "third_party/musl/ndk_script/adapter/libc.ndk.json"),
        "32f1c4511f026c48560b8c09e508dd848f07b8313721b5d0ad7b8c1acc9f07a2", directory("interface_sdk_c"),
    )
    unwind = source(
        f"https://github.com/llvm/llvm-project/releases/download/llvmorg-{UNWIND}/libunwind-{UNWIND}.src.tar.xz",
        ("LICENSE.TXT", "src/", "include/"),
        "c5c972740430e091abd7eca1029360df777eaf1a3e8a2d5f68a5188eea78bf49", directory(f"libunwind-{UNWIND}.src"),
    )
    part = {
        "licenses/ohos-musl.txt": musl["COPYRIGHT"],
        "licenses/ohos-api.txt": public["LICENSE"],
        "licenses/ohos-api-musl.txt": public["third_party/musl/COPYRIGHT"],
        "licenses/ohos-libunwind.txt": unwind["LICENSE.TXT"],
    }
    for name, data in linux.items():
        if re.match(r"include/(any|arm|aarch64|loongarch|x86)-linux-any/", name):
            part[name.replace("include/", "include/ohos/", 1)] = data
        elif name in ("licenses/zig.txt", "licenses/gpl-2.0.txt", "licenses/linux-syscall-note.txt"):
            part[name] = data
    for name, data in unwind.items():
        if name.startswith(("src/", "include/")):
            part["ohos/libunwind/" + name] = data
    for name, data in public.items():
        prefix = "third_party/musl/ndk_musl_include/"
        if name.startswith(prefix):
            part["include/ohos/public/" + name[len(prefix):]] = data
    for name, data in musl.items():
        if re.fullmatch(r"arch/[^/]+/bits/[^/]+\.h", name):
            part["include/ohos/" + name[5:]] = data
        elif name.startswith(("crt/", "src/", "include/", "porting/")) or name.endswith(("/crt_arch.h", "/crtbrand.s")):
            part["ohos/musl/" + name] = data
    for arch in ARCHES:
        prefix = f"include/ohos/{arch}/bits/"
        types = musl[f"arch/{arch}/bits/alltypes.h.in"] + musl["include/alltypes.h.in"]
        part[prefix + "alltypes.h"] = subprocess.run(
            ["sed", "-e", musl["tools/mkalltypes.sed"].decode()], input=types, capture_output=True, check=True
        ).stdout
        calls = musl[f"arch/{arch}/bits/syscall.h.in"]
        part[prefix + "syscall.h"] = calls + calls.replace(b"__NR_", b"SYS_")
    for abi in ("arm", "lp64"):
        part[f"ohos/{abi}.symbols"] = exports(public["third_party/musl/ndk_script/adapter/libc.ndk.json"], abi == "arm")
    part["parts/ohos"] = f"""data-{version}
Generated by scripts/ohos-pack.py. Upstream licenses in licenses/:
OpenHarmony third_party_musl {MUSL}: startup sources and generated bits (ohos-musl.txt).
OpenHarmony interface_sdk_c {API}: public C headers and libc exports (ohos-api.txt, ohos-api-musl.txt).
Linux UAPI from this pack's Zig release (zig.txt, gpl-2.0.txt WITH linux-syscall-note.txt; see headers).
LLVM libunwind {UNWIND} (ohos-libunwind.txt, Apache-2.0 WITH LLVM-exception).
""".encode()
    return part
