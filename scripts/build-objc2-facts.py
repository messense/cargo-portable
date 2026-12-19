"""Compile positive live observations into offline macOS framework availability facts."""

import argparse
import gzip
import hashlib
import json
import lzma
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import objc2_runtime as runtime

ARCHES = ("arm64", "x86_64")


def generator_hash():
    return runtime.inputs_hash([Path(__file__), Path(runtime.__file__),
                                Path(__file__).with_name("build-objc2-stubs.py"),
                                *runtime.CURATED, runtime.DATA / "macos-additions.json"])


def build(overlay, profiles, output):
    entries = sorted(runtime.frameworks(overlay, require_unfiltered=True))
    for name, path, _ in entries:
        if path != runtime.install_name(name):
            raise SystemExit(f"unexpected candidate path for {name}")

    releases = {}
    provenance = {}
    loaded = {}
    for file in profiles:
        raw = file.read_bytes()
        profile = json.loads(gzip.decompress(raw))
        if profile.get("schema") != 1 or "states" not in profile or "images" in profile:
            raise SystemExit(f"expected a live schema 1 observation profile: {file}")
        observed = runtime.decode_observations(profile, entries)
        arch = profile["arch"]
        major, minor, patch = runtime.version(profile["version"])
        version = f"{major}.{minor}" + (f".{patch}" if patch else "")
        pair = releases.setdefault(version, {})
        if arch in pair:
            raise SystemExit(f"duplicate observations for {version} {arch}")
        if not profile.get("build") or "+" not in profile["states"]:
            raise SystemExit(f"missing build or no positive observations: {file}")
        info = provenance.setdefault(version, {"build": profile["build"]})
        if profile["build"] != info["build"]:
            raise SystemExit(f"different builds for macOS {version}")
        info[arch] = {"candidates": profile["candidates"], "sha256": hashlib.sha256(raw).hexdigest()}
        if "translated" in profile:
            info[arch]["translated"] = profile["translated"]
        pair[arch] = {key for key, state in observed.items() if state == "present"}
        paths = {path for (path, _), state in observed.items() if state != "unknown"}
        loaded[version] = loaded.get(version, paths) & paths

    # A linked client keeps the same install name on later releases. Intersect
    # exact (path, entry) pairs, never inferring presence from a failed load.
    available = {}
    facts = {}
    generator = generator_hash()
    shared_paths = set().union(*loaded.values())
    for version in sorted(releases, key=runtime.version, reverse=True):
        pair = releases[version]
        if set(pair) != set(ARCHES):
            raise SystemExit(f"expected both architectures for macOS {version}")
        if available:
            for arch in ARCHES:
                pair[arch] &= available[arch]
        available = pair
        # The install name is shared even when individual exports are not.
        shared_paths &= loaded[version]
        frameworks = {}
        for name, default, groups in entries:
            unavailable = runtime.unavailable(name, runtime.version(version))
            for path in (default, runtime.historical_path(name)):
                if path not in shared_paths:
                    continue
                arm, intel = ({s for s in groups[a] - unavailable if (path, s) in available[a]} for a in ARCHES)
                if arm or intel:
                    frameworks[name] = dict(path=path, common=sorted(arm & intel),
                                            arm64=sorted(arm - intel), x86_64=sorted(intel - arm))
                    break
        if not frameworks:
            raise SystemExit(f"no forward-compatible observations for macOS {version}")
        facts[version] = frameworks
        provenance[version].update(generator_sha256=generator, snapshot_sha256=runtime.snapshot_hash(frameworks))
        print(f"macOS {version}: {len(frameworks)} frameworks")

    output.mkdir(parents=True, exist_ok=True)
    data = json.dumps(facts, sort_keys=True, separators=(",", ":")).encode()
    (output / "objc2-facts.json.xz").write_bytes(lzma.compress(data))
    (output / "objc2-profiles.json").write_text(json.dumps(provenance, sort_keys=True, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("overlay", type=Path, help="unfiltered candidate archive")
    parser.add_argument("profiles", nargs="+", type=Path, help="paired live observations for each build")
    parser.add_argument("--output", type=Path, default=runtime.DATA)
    args = parser.parse_args()
    build(args.overlay, args.profiles, args.output)
