#!/usr/bin/env python3
"""Check the built-in macOS link stubs against real macOS systems.

Candidates come from the `.tbd` stubs in a directory, by default
crates/cross-sysroot/data. Runtime indexes (scan-macos-runtime) and live
profiles (observe-macos-runtime) are evidence for local review only: keep
them, and the reports made from them, out of the repository and the package.
"""

import argparse
import csv
import gzip
import hashlib
import io
import json
import re
import signal
import subprocess
import tarfile
from collections import Counter
from pathlib import Path

DATA = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data"
ARCHES = ("arm64", "x86_64")
TARGETS = {"arm64-macos": "arm64", "arm64e-macos": "arm64", "x86_64-macos": "x86_64"}
KINDS = {"symbols": "", "weak-symbols": "", "thread-local-symbols": "", "objc-classes": "@"}
STATES = {"+": "present", "-": "absent", "?": "unknown"}
# Pinned Apple silicon restore images for Tart guests. Big Sur cannot boot as a guest.
IMAGES = {
    "12": ("12.0.1", "21A559", "2021FCSFall/fullrestores/002-23780/D3417F21-41BD-4DDF-9135-FA5A129AF6AF"),
    "13": ("13.0", "22A380", "2022FallFCS/fullrestores/012-92188/2C38BCD1-2BFF-4A10-B358-94E8E28BE805"),
    "14": ("14.0", "23A344", "2023FallFCS/fullrestores/042-54934/0E101AD6-3117-4B63-9BF1-143B6DB9270A"),
}


def parse_tbd(text):
    """Yield (install name, {arch: entries}) for each document of a tbd v4 file.

    Entries are Mach-O symbol names, or `@Name` for an Objective-C class.
    """
    for document in text.split("--- !tapi-tbd")[1:]:
        install = re.search(r"^install-name:\s*'([^']+)'", document, re.MULTILINE)
        if not install:
            raise SystemExit("missing install name in a tbd document")
        entries = {arch: set() for arch in ARCHES}
        # Top-level keys start in column 0; exports and individual reexports both export.
        sections = re.split(r"^([a-z-]+):", document, flags=re.MULTILINE)[1:]
        for key, body in zip(sections[::2], sections[1::2]):
            if key not in ("exports", "reexports"):
                continue
            for block in body.split("- targets:")[1:]:
                targets, _, rest = block.partition("]")
                arches = {TARGETS[t] for t in re.findall(r"[\w.-]+", targets) if t in TARGETS}
                for kind, values in re.findall(r"([a-z-]+):\s*\[(.*?)\]", rest, re.DOTALL):
                    if kind not in KINDS:
                        continue
                    for value in re.findall(r"[^\s,']+", values):
                        # Skip linker directives such as $ld$previous.
                        if value.startswith("$ld$") or not (KINDS[kind] or value.startswith("_")):
                            continue
                        for arch in arches:
                            entries[arch].add(KINDS[kind] + value)
        yield install[1], entries


def stubs(directory):
    """Map each install name to its candidate entries, including gated declarations."""
    result = {}
    names = {}
    for path in sorted(Path(directory).glob("*.tbd")):
        for install, entries in parse_tbd(path.read_text(encoding="utf-8")):
            names.setdefault(path.stem, install)
            merged = result.setdefault(install, {arch: set() for arch in ARCHES})
            for arch in ARCHES:
                merged[arch] |= entries[arch]
    # Gated declarations live outside the stubs, keyed by framework or install name.
    additions = Path(directory) / "macos-additions.json"
    if additions.is_file():
        for key, symbols in json.loads(additions.read_text(encoding="utf-8")).items():
            install = key if key.startswith("/") else names.get(key)
            if install is None:
                raise SystemExit(f"no stub for {key} in macos-additions.json")
            for arch in ARCHES:
                result.setdefault(install, {a: set() for a in ARCHES})[arch].update(symbols)
    if not result:
        raise SystemExit(f"no .tbd stubs in {directory}")
    return {path: groups for path, groups in sorted(result.items()) if any(groups.values())}


def candidates(entries, arch):
    return [(path, entry) for path, groups in entries.items() for entry in sorted(groups[arch])]


def candidate_hash(pairs):
    return hashlib.sha256(json.dumps(pairs, separators=(",", ":")).encode()).hexdigest()


def probe_plan(entries):
    plan = {arch: [(path, sorted(groups[arch])) for path, groups in entries.items() if groups[arch]]
            for arch in ARCHES}
    return gzip.compress(json.dumps(plan).encode(), mtime=0)


def read_index(path):
    with gzip.open(path) as stream:
        index = json.load(stream)
    if index.get("arch") not in ("arm64", "arm64e", "x86_64", "x86_64h") or not index.get("images"):
        raise SystemExit(f"unsupported architecture or empty runtime index: {path}")
    for image in index["images"].values():
        image["exports"] = set(image["exports"])
    return index


def target_arch(index):
    return {"arm64e": "arm64", "x86_64h": "x86_64"}.get(index["arch"], index["arch"])


def resolve(index, path, symbol, seen=frozenset()):
    """Follow aliases, re-exported libraries and forwarded symbols like dyld."""
    path = index["aliases"].get(path, path)
    image = index["images"].get(path)
    if image is None:
        return "unknown"
    if symbol in image["exports"]:
        return "present"
    if (path, symbol) in seen:
        return "absent"
    seen = seen | {(path, symbol)}
    if symbol in image["forwards"]:
        return resolve(index, *image["forwards"][symbol], seen)
    status = "absent"
    for dep in image["reexports"]:
        result = resolve(index, dep, symbol, seen)
        if result == "present":
            return result
        if result == "unknown":
            status = result
    return status


def references(entry):
    if entry.startswith("@"):
        return [prefix + entry[1:] for prefix in ("_OBJC_CLASS_$_", "_OBJC_METACLASS_$_")]
    return [entry]


def check_entry(index, path, entry):
    results = {ref: resolve(index, path, ref) for ref in references(entry)}
    status = min(results.values(), key=("absent", "unknown", "present").index)
    return status, " ".join(k for k, v in results.items() if v != "present")


def decode_observations(profile, entries):
    arch = profile.get("arch")
    if arch not in ARCHES or profile.get("schema") != 1:
        raise SystemExit("unsupported observation profile")
    pairs = candidates(entries, arch)
    states = profile.get("states")
    if (profile.get("candidates") != candidate_hash(pairs) or not isinstance(states, str)
            or len(states) != len(pairs) or not set(states) <= STATES.keys()):
        raise SystemExit("observations were collected from different stubs")
    return {pair: STATES[state] for pair, state in zip(pairs, states)}


def compare(index, entries, observations=None):
    arch = target_arch(index)
    observed = None
    if observations is not None:
        if (observations["version"], observations["build"], observations["arch"]) != (
                index["version"], index["build"], arch):
            raise SystemExit("observations require the same macOS build and target architecture")
        observed = decode_observations(observations, entries)
    for path, entry in candidates(entries, arch):
        row = [index["version"], index["build"], index["arch"], path, entry,
               *check_entry(index, path, entry)]
        if observed is not None:
            row.append(observed[path, entry])
        yield row


# Monterey lacks shared folders. Use one SSH connection and only built-in guest tools.
GUEST = """set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
tar -xf -
for arch in arm64 x86_64; do
    /usr/bin/arch -$arch ./probe plan.gz "$arch.gz" >&2
done
COPYFILE_DISABLE=1 tar -cf - arm64.gz x86_64.gz
"""


def run_guest(vm, user, payload):
    with subprocess.Popen(["tart", "run", "--no-graphics", vm]) as boot:
        try:
            ip = subprocess.check_output(["tart", "ip", "--wait", "180", vm], text=True).strip()
            if boot.poll() is not None:
                raise SystemExit(f"failed to start {vm}; check that it is stopped")
            return subprocess.check_output([
                "ssh", "-T", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes",
                f"-oHostKeyAlias={vm}", "-oConnectTimeout=5", "-oConnectionAttempts=30",
                "-l", user, ip, GUEST,
            ], input=payload, timeout=300)
        finally:
            # Signal only the VM process we started, never a pre-existing session.
            if boot.poll() is None:
                boot.send_signal(signal.SIGINT)
                try:
                    boot.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    boot.kill()


def guest_profiles(data, entries, version, build):
    result = {}
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for arch in ARCHES:
            raw = archive.extractfile(f"{arch}.gz").read()
            profile = json.loads(gzip.decompress(raw))
            if (profile["version"], profile["build"], profile["arch"]) != (version, build, arch):
                raise SystemExit(f"expected macOS {version} ({build}) {arch}, check guest updates")
            if profile.get("translated") is not (arch == "x86_64"):
                raise SystemExit(f"unexpected Rosetta status for {arch}")
            decode_observations(profile, entries)
            if "+" not in profile["states"]:
                raise SystemExit(f"no symbols resolved on {arch}")
            result[arch] = raw
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    plan = commands.add_parser("plan", help="write a probe plan for observe-macos-runtime")
    plan.add_argument("output", type=Path)
    check = commands.add_parser("check", help="compare the stubs with one runtime index")
    check.add_argument("index", type=Path)
    check.add_argument("report", type=Path)
    check.add_argument("--observations", type=Path, help="observe-macos-runtime profile")
    create = commands.add_parser("create", help="install a pinned restore image as a Tart guest")
    create.add_argument("release", choices=IMAGES)
    collect = commands.add_parser("collect", help="probe prepared Tart guests one at a time")
    collect.add_argument("output", type=Path)
    collect.add_argument("probe", type=Path, help="ad-hoc signed Universal2 observe-macos-runtime")
    collect.add_argument("user", help="guest SSH user")
    collect.add_argument("releases", choices=IMAGES, nargs="+")
    for cmd in (plan, check, collect):
        cmd.add_argument("--stubs", type=Path, default=DATA, help="directory of .tbd stubs")
    args = parser.parse_args()

    if args.command == "create":
        version, build, path = IMAGES[args.release]
        url = f"https://updates.cdn-apple.com/{path}/UniversalMac_{version}_{build}_Restore.ipsw"
        vm = f"macos-{build}"
        subprocess.run(["tart", "create", "--from-ipsw", url, vm], check=True)
        subprocess.run(["tart", "run", vm], check=True)
        return

    entries = stubs(args.stubs)
    if args.command == "plan":
        args.output.write_bytes(probe_plan(entries))
    elif args.command == "check":
        observations = None
        header = ["version", "build", "arch", "install_name", "entry", "status", "unresolved"]
        if args.observations:
            with gzip.open(args.observations) as stream:
                observations = json.load(stream)
            header.append("observed")
        rows = list(compare(read_index(args.index), entries, observations))
        with args.report.open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(header)
            writer.writerows(rows)
        print(f"{len(rows)} entries: {dict(Counter(r[5] for r in rows))}")
        if observations is not None:
            print(f"index vs observed: {dict(Counter((r[5], r[7]) for r in rows))}")
    else:
        if not args.probe.is_file():
            parser.error(f"expected a probe executable: {args.probe}")
        data = probe_plan(entries)
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w") as archive:
            archive.add(args.probe.resolve(), arcname="probe")
            info = tarfile.TarInfo("plan.gz")
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        for release in args.releases:
            version, build, _ = IMAGES[release]
            output = args.output / release
            if output.exists():
                raise SystemExit(f"refusing to overwrite {output}")
            result = run_guest(f"macos-{build}", args.user, payload.getvalue())
            pair = guest_profiles(result, entries, version, build)
            output.mkdir(parents=True)
            for arch, raw in pair.items():
                (output / f"{arch}.observed.gz").write_bytes(raw)
            print(f"macOS {version} ({build}): wrote both profiles to {output}")


if __name__ == "__main__":
    main()
