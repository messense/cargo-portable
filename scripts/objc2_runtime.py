"""Shared macOS framework candidates, runtime indexes and live observations."""

import gzip
import hashlib
import json
from pathlib import Path
import re
import tarfile
import urllib.request

DATA = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/data"
ADDITIONS = json.loads((DATA / "macos-additions.json").read_text())
CURATED = [p for p in DATA.glob("*.tbd") if p.name[0].isupper()]


def fetch(url, digest):
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise SystemExit(f"unexpected checksum for {url}")
    return data


def install_name(name):
    version = "C" if name in ("AppKit", "Foundation") else "A"
    return f"/System/Library/Frameworks/{name}.framework/Versions/{version}/{name}"


def version(value):
    if not re.fullmatch(r"[0-9]+\.[0-9]+(?:\.[0-9]+)?", value):
        raise ValueError(f"expected major.minor[.patch], got {value!r}")
    major, minor, *patch = map(int, value.split("."))
    return major, minor, patch[0] if patch else 0


def unavailable(name, deployment):
    return {symbol for symbol, floor in ADDITIONS.get(name, {}).items()
            if version(floor) > deployment}


def inputs_hash(files):
    digest = hashlib.sha256()
    for file in sorted(files, key=lambda p: p.name):
        digest.update(file.name.encode() + b"\0")
        digest.update(hashlib.sha256(file.read_bytes()).digest())
    return digest.hexdigest()


def snapshot_hash(frameworks):
    data = json.dumps(frameworks, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(data).hexdigest()


def exports(text):
    # Read only the direct export groups emitted by build-objc2-stubs.py and its seeds.
    entries = {"arm64": set(), "x86_64": set()}
    for block in text.partition("\nexports:\n")[2].split("  - targets: [ ")[1:]:
        targets, _, body = block.partition(" ]\n")
        for kind, values in re.findall(r"(symbols|objc-classes): \[ (.*?) \]", body, re.S):
            prefix = "@" if kind == "objc-classes" else ""
            for target in targets.split(", "):
                entries[target.removesuffix("-macos")].update(
                    prefix + value.strip() for value in values.split(",")
                )
    return entries


def frameworks(overlay, *, require_unfiltered=False):
    # Skip the install-name copy of ColorSync and the libobjc runtime stub.
    with tarfile.open(overlay) as archive:
        for member in archive:
            if require_unfiltered and member.name == "licenses/objc2-runtime.json":
                raise SystemExit("collect observations against the unfiltered overlay")
            match = re.fullmatch(r"System/Library/Frameworks/(\w+)\.framework/\1\.tbd", member.name)
            if not match:
                continue
            text = archive.extractfile(member).read().decode()
            install = re.search(r"^install-name:\s*'([^']+)'", text, re.M)
            if not install:
                raise SystemExit(f"missing install name in {member.name}")
            yield match[1], install[1], exports(text)


def read_index(path, entries=None):
    with gzip.open(path) as stream:
        index = json.load(stream)
    if entries is not None and "states" in index:
        index["observed"] = decode_observations(index, entries)
        index["loaded"] = {p for (p, _), state in index["observed"].items() if state != "unknown"}
        return index
    if index["arch"] not in ("arm64", "arm64e", "x86_64", "x86_64h") or not index.get("images"):
        raise SystemExit(f"unsupported architecture or empty runtime index: {path}")
    for image in index["images"].values():
        image["exports"] = set(image["exports"])
    return index


def target_arch(index):
    return {"arm64e": "arm64", "x86_64h": "x86_64"}.get(index["arch"], index["arch"])


def resolve(index, path, symbol, seen=frozenset()):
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


def framework_path(index, name, expected):
    if "observed" in index:
        if expected in index["loaded"]:
            return expected, "matched"
        alternate = historical_path(name)
        return (alternate, "alternate") if alternate in index["loaded"] else ("", "unknown")
    path = index["aliases"].get(expected, expected)
    if path in index["images"]:
        return path, "matched"
    # A unique historical location is evidence about its exports only.
    candidates = [p for p in index["images"] if p.startswith("/System/Library/Frameworks/")
                  and f"/{name}.framework/" in p and p.endswith("/" + name)]
    return (candidates[0], "alternate") if len(candidates) == 1 else ("", "unknown")


def references(entry):
    if entry.startswith("@"):
        return [prefix + entry[1:] for prefix in ("_OBJC_CLASS_$_", "_OBJC_METACLASS_$_")]
    return [entry]


def check_entry(index, path, entry):
    if "observed" in index:
        # A profile cannot answer for a different historical install name.
        return index["observed"].get((path, entry), "unknown"), ""
    results = {ref: resolve(index, path, ref) for ref in references(entry)}
    status = min(results.values(), key=("absent", "unknown", "present").index)
    return status, " ".join(k for k, v in results.items() if v != "present")


STATES = {"+": "present", "-": "absent", "?": "unknown"}


def candidate_hash(candidates):
    return hashlib.sha256(json.dumps(candidates, separators=(",", ":")).encode()).hexdigest()


def historical_path(name):
    # Additional probe locations, never evidence of availability on their own.
    root = "/System/Library/Frameworks"
    if name == "ExternalAccessory":
        return f"{root}/{name}.framework/{name}"
    parent = {"AVFAudio": "AVFoundation", "QuickLookUI": "Quartz"}.get(name)
    if parent:
        return f"{root}/{parent}.framework/Versions/A/Frameworks/{name}.framework/Versions/A/{name}"


def probe_paths(entries):
    for name, path, groups in entries:
        yield path, groups
        alternate = historical_path(name)
        if alternate and alternate != path:
            yield alternate, groups


def decode_observations(profile, entries):
    arch = profile.get("arch")
    if arch not in ("arm64", "x86_64"):
        raise SystemExit("unsupported observation architecture")
    schema = profile.get("schema", 0)
    if schema not in (0, 1):
        raise SystemExit("unsupported observation schema")
    paths = probe_paths(entries) if schema else ((p, g) for _, p, g in entries)
    candidates = [(path, entry) for path, groups in paths for entry in sorted(groups[arch])]
    states = profile.get("states")
    if (profile.get("candidates") != candidate_hash(candidates) or not isinstance(states, str)
            or len(states) != len(candidates) or not set(states) <= STATES.keys()):
        raise SystemExit("invalid observations or different overlay candidates")
    return {key: STATES[state] for key, state in zip(candidates, states)}


def compare(index, overlay, observations=None):
    arch = target_arch(index)
    entries = sorted(frameworks(overlay))
    if observations is not None:
        if (observations["version"], observations["build"], observations["arch"]) != (
                index["version"], index["build"], arch):
            raise SystemExit("observations require the same macOS build and target architecture")
        observed = decode_observations(observations, entries)
        names = {path: name for name, expected, _ in entries for path in (expected, historical_path(name))}
        for (expected, entry), state in observed.items():
            path = index["aliases"].get(expected, expected)
            match = "matched" if path in index["images"] else "unknown"
            yield [index["version"], index["build"], index["arch"], names[expected], entry, expected,
                   path, match, *check_entry(index, expected, entry), state]
        return
    for name, expected, groups in entries:
        path, match = framework_path(index, name, expected)
        for entry in sorted(groups[arch]):
            yield [index["version"], index["build"], index["arch"], name, entry, expected,
                   path, match, *check_entry(index, path, entry)]
