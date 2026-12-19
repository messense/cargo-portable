"""Build an experimental macOS framework overlay from objc2 0.3.2, without Xcode.

Usage: python3 -I scripts/build-objc2-stubs.py [--deployment-target VERSION
       --runtime FILE ... [--forward-runtime FILE ...]] <overlay.tar.xz>
Extract over a private copy of the generated sysroot, never an installed SDK.
"""

import argparse
import io
import json
from pathlib import Path
import re
import sys
import tarfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import objc2_runtime as runtime
from objc2_runtime import ADDITIONS, DATA, exports, fetch, install_name, version

TARGETS = "x86_64-macos, arm64-macos"

# The release repository holds platform and link configuration; its generated
# submodule holds the actual Rust declarations. Pin the two together.
OBJC2 = "7b1abfd750a2cacaea71d6a56ecfb83cb7de560b"
GENERATED = "4c2d6fb86d17ed4b4b7e68e80994788b60521987"
MIT = "ee9a7ada2131f5944b8750428e265c15632f2a19"  # License text added after 0.3.2.

# Imports absent from the generated bindings. winit 0.30.13's macOS ffi.rs
# also documents the two private blur functions and the ColorSync re-export.
EXTRA = {
    "Carbon": (
        "LMGetKbdType TISCopyCurrentKeyboardLayoutInputSource "
        "TISGetInputSourceProperty kTISPropertyUnicodeKeyLayoutData UCKeyTranslate"
    ),
    "Metal": "MTLCopyAllDevices",
    "CoreServices": "UCKeyTranslate",
    "CoreVideo": "CVDisplayLinkRelease",
    "CoreGraphics": (
        "CGSMainConnectionID CGSSetWindowBackgroundBlurRadius "
        # core-graphics 0.23.2, src/context.rs
        "CGContextRetain CGContextRelease CGBitmapContextCreate"
    ),
}


def declarations(source):
    # Many bindings use a private extern declaration nested in a Rust wrapper.
    # Match the pinned translator's blocks, not methods or the wrapper itself.
    for _, block in re.findall(r'^( *)extern "C(?:-unwind)?" \{\n(.*?)^\1\}', source, re.M | re.S):
        alias = None
        for line in block.splitlines():
            if match := re.search(r'link_name = "([\w$]+)"', line):
                alias = match[1]
            if match := re.match(r" +(?:pub )?(?:fn|static(?: mut)?) (\w+)", line):
                yield "_" + (alias or match[1])
                alias = None
    for block in re.findall(r"^extern_class!\(\n(.*?)^\);", source, re.M | re.S):
        match = re.search(r'#\[name = "(\w+)"\]|pub struct (\w+)', block)
        if not match:
            raise ValueError(f"unrecognized extern_class!: {block}")
        yield "@" + (match[1] or match[2])


def filter_runtime(kept, candidates, indexes, deployment, forward):
    evidence = []

    def prune(index, locations, role):
        arch = runtime.target_arch(index)
        record = {key: index[key] for key in ("version", "build", "arch")}
        record.update(role=role, source="observations" if "observed" in index else "index")
        if "observed" in index:
            record.update(schema=index.get("schema", 0), candidates=index["candidates"])
            if "translated" in index:
                record["translated"] = index["translated"]
        evidence.append(record)
        removed = unknown = 0
        for name, path in locations.items():
            symbols = kept[name][arch]
            for entry in symbols.copy():
                status, _ = runtime.check_entry(index, path, entry)
                if status == "absent":
                    symbols.remove(entry)
                    removed += 1
                elif status == "unknown":
                    unknown += 1
        print(f"macOS {index['version']} ({index['build']}) {index['arch']}: "
              f"removed {removed}, kept {unknown} unknown")

    snapshot = None
    caches = set()
    targets = set()
    paths = {name: set() for name in kept}
    alternates = set()
    for file in indexes:
        index = runtime.read_index(file, candidates)
        release = version(index["version"])
        if release[:2] != deployment[:2] or (deployment[2] and release != deployment):
            raise SystemExit(f"runtime {file} does not match deployment target")
        if snapshot and snapshot != (release, index["build"]):
            raise SystemExit("target runtimes must come from the same macOS build")
        snapshot = release, index["build"]
        if index["arch"] in caches:
            raise SystemExit(f"duplicate runtime architecture: {index['arch']}")
        caches.add(index["arch"])
        targets.add(runtime.target_arch(index))
        locations = {}
        for name in kept:
            path, match = runtime.framework_path(index, name, install_name(name))
            locations[name] = path
            paths[name].add(path)
            if match == "alternate":
                alternates.add(name)
        prune(index, locations, "target")
        del index  # Each cache can contain millions of symbols.

    for arch in sorted({"arm64", "x86_64"} - targets):
        print(f"{arch}: no target runtime supplied; exports not runtime-checked")

    # A v4 stub shares one install name across both architectures.
    replacements = {}
    for name in sorted(alternates):
        if len(paths[name] - {""}) > 1:
            raise SystemExit(f"conflicting runtime install names for {name}")
        if len(targets) < 2 or "" in paths[name]:
            print(f"{name}: keeping original install name without evidence for both architectures")
            continue
        path, = paths[name]
        if not re.fullmatch(r"/System/Library/Frameworks/(?:[\w.-]+/)+[\w.-]+", path) or ".." in Path(path).parts:
            raise SystemExit(f"invalid runtime install name: {path!r}")
        replacements[install_name(name)] = path

    # A client still loads the target's install name on newer systems. Only
    # aliases and re-exports can establish that path, not a same-named bundle.
    locations = {name: replacements.get(install_name(name), install_name(name)) for name in kept}
    seen = set()
    for file in forward:
        index = runtime.read_index(file, candidates)
        release = version(index["version"])
        if release <= snapshot[0]:
            raise SystemExit(f"forward runtime {file} must be newer than the target runtime")
        if runtime.target_arch(index) not in targets:
            raise SystemExit(f"forward runtime {file} has no matching target architecture")
        key = release, index["build"], index["arch"]
        if key in seen:
            raise SystemExit(f"duplicate forward runtime: {file}")
        seen.add(key)
        prune(index, locations, "forward")
        del index
    return replacements, {
        "schema": 1, "deployment": deployment, "architectures": sorted(targets),
        "runtimes": sorted(evidence, key=lambda r: (r["role"], r["version"], r["build"], r["arch"])),
    }


def filter_stubs(stubs, included, indexes, deployment, forward=()):
    # Profiles cover the unfiltered overlay, even for frameworks newer than the target.
    candidates = [(name, install_name(name), exports(stubs[name].decode())) for name in sorted(stubs)]
    kept = {name: {arch: group.copy() for arch, group in groups.items()}
            for name, _, groups in candidates if name in included}

    # Before 10.13, ColorSync's install name was ApplicationServices.
    if "ColorSync" not in included and "ApplicationServices" in included:
        for arch, symbols in exports(stubs["ColorSync"].decode()).items():
            kept["ApplicationServices"][arch].update(symbols)

    replacements, manifest = filter_runtime(kept, candidates, indexes, deployment, forward)
    for name in included:
        for entries in kept[name].values():
            entries.difference_update(runtime.unavailable(name, deployment))
        header = stubs[name].decode().removesuffix("...\n").partition("exports:\n")[0]
        for original, replacement in replacements.items():
            header = header.replace(f"'{original}'", f"'{replacement}'")
        arm, intel = kept[name]["arm64"], kept[name]["x86_64"]
        stubs[name] = render(header, [
            (TARGETS, arm & intel), ("arm64-macos", arm - intel), ("x86_64-macos", intel - arm),
        ])
    return replacements, manifest


def stub(name, imports, colorsync=True):
    # Keep the curated stubs' architecture-specific groups intact. In particular
    # never promote a stret or LEGACYMAC entry to a two-architecture export.
    seed = DATA / f"{name}.tbd"
    if seed.exists():
        text = seed.read_text().removesuffix("...\n")
        imports = imports.union(ADDITIONS.get(name, {})).difference(*exports(text).values())
    else:
        text = (
            f"--- !tapi-tbd\ntbd-version: 4\ntargets: [ {TARGETS} ]\n"
            f"install-name: '{install_name(name)}'\n"
        )
    if name == "ApplicationServices" and colorsync:
        text += (
            f"reexported-libraries:\n  - targets: [ {TARGETS} ]\n"
            f"    libraries: [ '{install_name('ColorSync')}' ]\n"
        )
    return render(text, [(TARGETS, imports)])


def render(text, groups):
    for targets, group in groups:
        if not group:
            continue
        if "\nexports:\n" not in text:
            text += "exports:\n"
        text += f"  - targets: [ {targets} ]\n"
        for kind, prefix in [("symbols", "_"), ("objc-classes", "@")]:
            values = sorted(s.removeprefix("@") for s in group if s.startswith(prefix))
            if values:
                text += f"    {kind}: [ {', '.join(values)} ]\n"
    return (text + "...\n").encode()


def build(output, deployment, indexes, forward):
    root = "https://codeload.github.com/madsmtm"
    config = fetch(
        f"{root}/objc2/tar.gz/{OBJC2}",
        "a6685e9b30da4c2b9ed807e8344d7248447daf1d5ab5b7af4fa3755545f96a4d",
    )
    bindings = fetch(
        f"{root}/objc2-generated/tar.gz/{GENERATED}",
        "98491754d168fa67140b84d35935be1ad83b18534947ec457eac362775e93f60",
    )
    license_text = fetch(
        f"https://raw.githubusercontent.com/madsmtm/objc2/{MIT}/LICENSE-MIT.txt",
        "f6a2e783669a0dd7a2c3b8a4f76db40ae49033e66e1bdc30f3aa25fe5577b070",
    )
    files = {
        "licenses/objc2-MIT.txt": license_text,
        "licenses/objc2-APACHE.txt": (DATA / "objc2-APACHE.txt").read_bytes(),
        "licenses/ABI.txt": (DATA / "LICENSES").read_bytes(),
    }
    frameworks = {}
    minimum = {}
    with tarfile.open(fileobj=io.BytesIO(config), mode="r:gz") as archive:
        files["licenses/objc2.md"] = archive.extractfile(f"objc2-{OBJC2}/LICENSE.md").read()
        for member in archive:
            if not re.fullmatch(
                r"[^/]+/framework-crates/[^/]+/translation-config.toml", member.name
            ):
                continue
            cfg = tomllib.load(archive.extractfile(member))
            if "macos" in cfg and cfg.get("link", True) and not cfg.get("located-outside-sdk"):
                frameworks[cfg["framework"]] = cfg["crate"]
                minimum[cfg["framework"]] = version(cfg["macos"])
    symbols = {}
    with tarfile.open(fileobj=io.BytesIO(bindings), mode="r:gz") as archive:
        for member in archive:
            if member.isfile() and member.name.endswith(".rs"):
                name = member.name.split("/")[1]
                if name in frameworks:
                    source = archive.extractfile(member).read().decode()
                    symbols.setdefault(name, set()).update(declarations(source))
    if frameworks.keys() != symbols.keys():
        raise SystemExit(f"missing generated sources: {frameworks.keys() - symbols.keys()}")
    for name, imports in EXTRA.items():
        symbols.setdefault(name, set()).update("_" + s for s in imports.split())
    included = {name for name in frameworks if not deployment or minimum[name] <= deployment}
    files["usr/lib/libobjc.tbd"] = (DATA / "libobjc.tbd").read_bytes()
    stubs = {name: stub(name, imports, "ColorSync" in included) for name, imports in symbols.items()}
    replacements = {}
    if indexes:
        replacements, manifest = filter_stubs(stubs, included, indexes, deployment, forward)
        files["licenses/objc2-runtime.json"] = json.dumps(manifest, indent=2, sort_keys=True).encode()
    for name in included:
        files[f"System/Library/Frameworks/{name}.framework/{name}.tbd"] = stubs[name]
    # lld resolves -framework by the flat path, re-exports by install name.
    if "ColorSync" in included:
        original = install_name("ColorSync")
        files[replacements.get(original, original).lstrip("/") + ".tbd"] = files[
            "System/Library/Frameworks/ColorSync.framework/ColorSync.tbd"
        ]
    files["licenses/objc2-sources.txt"] = (
        f"objc2 0.3.2 (MIT) {OBJC2}\nobjc2-generated {GENERATED}\n"
        f"MIT notice from {MIT}\n"
        "Supplemental imports: winit 0.30.13, core-graphics 0.23.2, objc2 runtime, "
        "tao 0.34.8, metal 0.31.0, objc2-exception-helper 0.1.1.\n"
        + "".join(f"{k}: {frameworks[k]}\n" for k in sorted(included))
    ).encode()
    write_archive(output, files)
    print(f"{len(included)} frameworks, {output.stat().st_size} bytes")


def write_archive(output, files):
    with tarfile.open(output, "w:xz") as archive:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--deployment-target", type=version, help="macOS major.minor[.patch]")
    parser.add_argument("--runtime", type=Path, action="append", default=[], metavar="FILE",
                        help="target observation profile or runtime index; repeat per architecture")
    parser.add_argument("--forward-runtime", type=Path, action="append", default=[], metavar="FILE",
                        help="check a newer observation profile or runtime index; repeat per architecture")
    args = parser.parse_args()
    if args.forward_runtime and not args.runtime:
        parser.error("--forward-runtime requires a target --runtime")
    if bool(args.runtime) != bool(args.deployment_target):
        parser.error("use --runtime and --deployment-target together")
    build(args.output, args.deployment_target, args.runtime, args.forward_runtime)
