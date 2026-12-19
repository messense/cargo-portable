"""Collect independent client evidence, separate from live macOS observations."""

import argparse
import hashlib
import json
import lzma
from pathlib import Path
import sys
import shutil
import subprocess
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import objc2_runtime as runtime

FACTS = runtime.DATA / "objc2-facts.json.xz"
CORPUS = Path(__file__).with_name("macos-consumers.txt")


def binaries(path, member):
    if member:
        tool = shutil.which("7zz") or shutil.which("7z") or shutil.which("7zzs")
        if not tool:
            raise SystemExit("install 7-Zip to read DMG members")
        yield member, subprocess.check_output([tool, "x", "-so", str(path.resolve()), member])
        return
    if path.suffix not in (".whl", ".zip"):
        yield path.name, path.read_bytes()
        return
    with zipfile.ZipFile(path) as archive:
        for info in archive.infolist():
            with archive.open(info) as stream:
                magic = stream.read(4)
                if magic in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"):
                    yield info.filename, magic + stream.read()


def observed(facts):
    # The earliest snapshot already intersects all later live measurements.
    first = min(facts, key=runtime.version)
    allowed = {"arm64": {}, "x86_64": {}}
    for framework in facts[first].values():
        for arch, paths in allowed.items():
            entries = framework["common"] + framework[arch]
            paths[framework["path"]] = {ref for entry in entries
                                        for ref in runtime.references(entry)}
    return allowed


def evidence(client, allowed):
    paths = allowed[client["arch"]]
    # Keep load-only frameworks and exact Mach-O names. A class reference
    # alone is not evidence that the client also needed the metaclass.
    return {path: sorted(paths[path].intersection(names))
            for path, names in client["frameworks"].items() if path in paths}


def snapshots(clients, frameworks, curated):
    # An install name is shared by both slices. Never promote a one-sided
    # framework load, or a class import to a metaclass export.
    loaded = {arch: {} for arch in ("arm64", "x86_64")}
    additions = {(11, 0, 0): []}
    for client in clients:
        minimum = max((11, 0, 0), tuple(client["minimum"]))
        additions.setdefault(minimum, []).append((client["arch"], client["frameworks"]))
    for name, text in curated.items():
        path = frameworks[name]["path"]
        for arch, entries in runtime.exports(text).items():
            loaded[arch][path] = entries
        for symbol, floor in runtime.ADDITIONS.get(name, {}).items():
            for arch in loaded:
                additions.setdefault(runtime.version(floor), []).append((arch, {path: [symbol]}))
    releases = {}
    for minimum, groups in sorted(additions.items()):
        for arch, imports in groups:
            for path, symbols in imports.items():
                loaded[arch].setdefault(path, set()).update(symbols)
        snapshot = {}
        for name, framework in frameworks.items():
            path = framework["path"]
            if not all(path in paths for paths in loaded.values()):
                continue
            arm, intel = loaded["arm64"][path], loaded["x86_64"][path]
            for entries in (arm, intel):
                # A client's minimum cannot override a declared introduction.
                entries.difference_update(runtime.unavailable(name, minimum))
                for cls in [s for s in entries if s.startswith("@")]:
                    entries.difference_update(runtime.references(cls))
            snapshot[name] = dict(path=path, common=sorted(arm & intel),
                                  arm64=sorted(arm - intel), x86_64=sorted(intel - arm))
        if not releases or snapshot != next(reversed(releases.values())):
            major, minor, patch = minimum
            version = f"{major}.{minor}" + (f".{patch}" if patch else "")
            releases[version] = snapshot
    return releases


def provenance():
    return dict(corpus_sha256=hashlib.sha256(CORPUS.read_bytes()).hexdigest(),
                facts_sha256=hashlib.sha256(FACTS.read_bytes()).hexdigest(),
                curated_sha256=runtime.inputs_hash([*runtime.CURATED, runtime.DATA / "macos-additions.json"]),
                generator_sha256=runtime.inputs_hash([Path(__file__), Path(runtime.__file__),
                    runtime.DATA.parent / "examples/collect-macos-imports.rs"]))


def bundle(clients, facts, output):
    first = min(facts, key=runtime.version)
    curated = {file.stem: file.read_text() for file in runtime.CURATED}
    releases = {v: snapshot for v, snapshot in snapshots(clients, facts[first], curated).items()
                if runtime.version(v) < runtime.version(first)}
    if "11.0" not in releases or not curated.keys() <= releases["11.0"].keys():
        raise SystemExit("missing macOS 11 baseline or curated frameworks")
    manifest = provenance()
    index = {}
    for version, snapshot in releases.items():
        index[version] = dict(frameworks=len(snapshot), snapshot_sha256=runtime.snapshot_hash(snapshot), **manifest)
        print(f"macOS {version}: {len(snapshot)} frameworks including curated stubs")
    output.mkdir(parents=True, exist_ok=True)
    data = json.dumps(releases, sort_keys=True, separators=(",", ":")).encode()
    (output / "macos-consumers.json.xz").write_bytes(lzma.compress(data))
    (output / "macos-consumers.json").write_text(json.dumps(index, indent=2) + "\n")


def collect(args):
    raw = FACTS.read_bytes()
    facts = json.loads(lzma.decompress(raw))
    allowed = observed(facts)
    bundled = []
    sources = []
    totals = {arch: set() for arch in allowed}
    for line in CORPUS.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        digest, url, *member = line.split(maxsplit=2)
        path = args.directory / url.rsplit("/", 1)[1]
        if args.download and not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(runtime.fetch(url, digest))
        else:
            with path.open("rb") as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
                    raise SystemExit(f"checksum mismatch: {path}")
        slices = []
        for name, data in binaries(path, member[0] if member else None):
            try:
                clients = json.loads(subprocess.check_output([args.collector], input=data))
            except subprocess.CalledProcessError as exc:
                raise SystemExit(f"cannot scan {path}:{name}") from exc
            for client in clients:
                imports = evidence(client, allowed)
                if not imports:
                    continue
                minimum = tuple(client["minimum"])
                arch = client["arch"]
                record = dict(member=name, arch=arch, minimum=minimum, frameworks=imports)
                if args.bundle:
                    bundled.append(record)
                if minimum <= args.deployment_target:
                    totals[arch].update((p, s) for p, names in imports.items() for s in names)
                    slices.append(record)
        print(f"{path.name}: {len(slices)} contributing slices")
        sources.append(dict(url=url, sha256=digest, slices=slices))
    for arch, entries in totals.items():
        print(f"{arch}: {len(entries)} strong imports across {len({p for p, _ in entries})} frameworks")
    report = dict(schema=1, deployment=args.deployment_target, sources=sources,
                  facts_sha256=hashlib.sha256(raw).hexdigest())
    args.output.write_bytes(lzma.compress(json.dumps(report, sort_keys=True).encode()))
    if args.bundle:
        bundle(bundled, facts, args.bundle)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="local release archive directory")
    parser.add_argument("output", type=Path, help="consumer evidence report (.json.xz)")
    parser.add_argument("--download", action="store_true", help="download missing archives")
    parser.add_argument("--bundle", type=Path, help="also write versioned consumer facts to this directory")
    parser.add_argument("--deployment-target", type=runtime.version, default="11.0",
                        help="limit the report only (default: 11.0); bundles use all earlier clients")
    parser.add_argument("--collector", type=Path, default=Path("target/debug/examples/collect-macos-imports"))
    collect(parser.parse_args())
