#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["PyYAML==6.0.3"]
# ///
"""Build an offline evidence database. No Apple runtime inputs or inferred OS floors."""

import argparse
import fnmatch
import gzip
import hashlib
import json
import re
import tarfile
import urllib.request
import zipfile
from pathlib import Path

import yaml


def version(v):
    return tuple(map(int, v.split(".")))


def sources(cache):
    cache.mkdir(parents=True, exist_ok=True)
    files = {}
    for line in Path(__file__).with_name("sources.lock").read_text().splitlines():
        digest, name, url = line.split()
        path = cache / name
        data = path.read_bytes() if path.exists() else urllib.request.urlopen(url, timeout=60).read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"checksum mismatch: {name}")
        if not path.exists():
            path.write_bytes(data)
        files[name] = {"url": url, "sha256": digest}
    return files


def tbd(text):
    """Read the top-level provider and its in-file re-exports (Zig's libSystem)."""
    docs = list(yaml.safe_load_all(text.replace("--- !tapi-tbd", "---")))
    images = {doc["install-name"]: doc for doc in docs}
    root = docs[0]["install-name"]
    by_arch = {}
    for arch in ("arm64", "x86_64"):
        pending = [root]
        seen = set()
        names = set()
        while pending:
            path = pending.pop()
            if path in seen:
                continue
            seen.add(path)
            doc = images[path]
            target = arch + "-macos"
            if arch == "arm64" and target not in doc["targets"]:
                target = "arm64e-macos"
            if target not in doc["targets"]:
                continue
            for group in doc.get("reexported-libraries", []):
                if target in group["targets"]:
                    pending.extend(group["libraries"])
            # libsystem_c also re-exports individual names like _memcpy.
            for group in doc.get("exports", []) + doc.get("reexports", []):
                if target not in group["targets"]:
                    continue
                # $ld$hide and $ld$weak are linker directives, not importable names.
                names.update(s for s in group.get("symbols", []) if not s.startswith("$ld$"))
                names.update(group.get("weak-symbols", []))
                for cls in group.get("objc-classes", []):
                    names.update(("_OBJC_CLASS_$_" + cls, "_OBJC_METACLASS_$_" + cls))
        if names:
            by_arch[arch] = names
    return root, by_arch


def sdk_snapshot(path):
    with tarfile.open(path) as tar:
        prefix = path.name.split("-")[0] + ".sdk/"
        meta = json.load(tar.extractfile(prefix + "OpenSDK.json"))
        libs = {}
        for member in tar:
            name = member.name.removeprefix(prefix)
            if not member.isfile() or not re.fullmatch(r"usr/lib/lib[\w.]+\.tbd", name):
                continue
            if not any(fnmatch.fnmatchcase(name, pattern) for pattern in meta["own_files"]):
                raise ValueError(f"not an Open SDK own file: {name}")
            provider, exports = tbd(tar.extractfile(member).read().decode())
            libs[provider] = exports
        return meta["macos"]["version"], libs


def releases(path, providers):
    builds = {}
    with tarfile.open(path) as tar:
        for m in tar:
            if "/data/macos/releases/" not in m.name or not m.name.endswith(".json"):
                continue
            row = json.load(tar.extractfile(m))
            if row["isBeta"] or row["isRC"]:
                continue
            builds[row["buildNumber"]] = {
                "macos": row["osVersion"],
                "components": {
                    c["path"]: c["version"]
                    for c in row["components"]
                    if c["source"] == "dyldCache" and c["path"] in providers
                },
            }
    return builds


def curl_history(path):
    added = {}
    with tarfile.open(path) as tar:
        for m in tar:
            if not re.search(r"/docs/libcurl/curl_\w+\.md$", m.name):
                continue
            text = tar.extractfile(m).read().decode()
            since = re.search(r"^Added-in: ([\d.]+)$", text, re.MULTILINE)
            if since:
                # curl_mprintf.md documents the whole printf family.
                names = text.split("# NAME\n", 1)[1].split(" - ", 1)[0]
                for name in re.findall(r"\bcurl_\w+", names):
                    added["_" + name] = since[1]
    return added


def declarations(lib, path):
    """Match declarations in pinned upstream files, including conditional APIs."""
    if lib == "libsqlite3":
        with zipfile.ZipFile(path) as z:
            text = z.read(next(n for n in z.namelist() if n.endswith("/sqlite3.h"))).decode()
        pattern = r"^SQLITE_API\b[^;{]*?\b(sqlite3_\w+)\s*\("
    elif lib == "libbz2":
        with tarfile.open(path) as tar:
            text = tar.extractfile(next(m for m in tar if m.name.endswith("/bzlib.h"))).read().decode()
        pattern = r"BZ_API\((BZ2_\w+)\)"
    else:
        text = path.read_text()
        if lib == "libpcap":
            # libpcap moved bpf_dump, bpf_image and bpf_validate out of pcap.h.
            text += "\n" + path.with_name(path.name.replace("libpcap-", "libpcap-bpf-")).read_text()
        pattern = {
            "libpcap": r"^PCAP_API\s+[^;()]*?\b((?:pcap|bpf)_\w+)\s*\(",
            "libexpat": r"XMLPARSEAPI\([^)]+\)\s*(XML_\w+)\s*\(",
            "libncurses": r"NCURSES_EXPORT\([^)]+\)\s*(\w+)\s*\(",
            "libxml2": r"^\s*(\w+);",
        }[lib]
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.DOTALL)
    return {"_" + name for name in re.findall(pattern, text, re.MULTILINE)}


def series(symbols, samples):
    # An omission is meaningful only within the scope of this particular source.
    covered = symbols.intersection(set().union(*samples.values()))
    keys = sorted(samples, key=version)
    return {
        "versions": keys,
        "listed": {s: "".join("1" if s in samples[k] else "0" for k in keys) for s in covered},
    }


def generate(stubs, cache):
    files = sources(cache)
    sdks = dict(sdk_snapshot(cache / n) for n in files if n.startswith("MacOSX"))
    curl = curl_history(cache / "curl.tgz")
    inputs = sorted(stubs.glob("lib*.tbd"))
    if not inputs:
        raise ValueError(f"no library stubs in {stubs}")
    additions = stubs / "macos-additions.json"
    gated = json.loads(additions.read_text()) if additions.exists() else {}
    providers = {}
    for path in inputs:
        name, exports = tbd(path.read_text())
        for arch, names in exports.items():
            if missing := set(gated.get(name, {})) - names:
                raise ValueError(f"missing exports in {name} ({arch}): {sorted(missing)}")
        if name in providers or set(exports) != {"arm64", "x86_64"}:
            raise ValueError(f"duplicate or incomplete provider: {name}")
        providers[name] = {
            "stub": path.name,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "architectures": {
                arch: {
                    "symbols": sorted(names),
                    "sdk": series(
                        names,
                        {
                            v: snapshot[name][arch]
                            for v, snapshot in sdks.items()
                            if arch in snapshot.get(name, {})
                        },
                    ),
                }
                for arch, names in exports.items()
            },
        }
    if missing := {p for p in gated if p.startswith("/usr/lib/")} - providers.keys():
        raise ValueError(f"missing system library stubs: {sorted(missing)}")
    builds = releases(cache / "macosdb.tgz", providers)
    for name, provider in providers.items():
        lib = Path(provider["stub"]).stem
        versions = {b["components"][name] for b in builds.values() if name in b["components"]}
        symbols = set().union(*(a["symbols"] for a in provider["architectures"].values()))
        if lib == "libcurl":
            provider["added_in"] = {s: curl[s] for s in symbols & curl.keys()}
        elif versions:
            samples = {
                v: declarations(lib, cache / f"{lib}-{v}") for v in versions if f"{lib}-{v}" in files
            }
            provider["upstream"] = series(symbols, samples)
            provider["unmatched_versions"] = sorted(versions - samples.keys(), key=version)
    return {
        "sources": files,
        "builds": builds,
        "providers": providers,
        "credits": [
            (
                "starhaven-io/macOSdb, https://github.com/starhaven-io/macOSdb, CC BY 4.0 "
                "https://creativecommons.org/licenses/by/4.0/ (selected stable dyldCache versions)"
            ),
            "Stub inventory and upstream declaration comparisons, not runtime guarantees.",
            (stubs / "LICENSES").read_text(),
        ],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stubs", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    db = generate(args.stubs, args.cache)
    args.output.write_bytes(gzip.compress(json.dumps(db, sort_keys=True).encode(), mtime=0))
    print(
        f"{len(db['providers'])} providers, {len(db['builds'])} builds, {args.output.stat().st_size} bytes"
    )
