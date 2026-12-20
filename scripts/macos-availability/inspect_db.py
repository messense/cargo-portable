#!/usr/bin/env python3
"""Query one build, or compare upstream predictions against private runtime indexes."""

import argparse
import csv
import gzip
import hashlib
import json
import sys
from collections import Counter
from pathlib import Path

CACHE_ARCH = {"arm64e": "arm64", "x86_64h": "x86_64"}


def read(path):
    with gzip.open(path) as f:
        return json.load(f)


def estimate(provider, symbol, component):
    if not component:
        return None
    if since := provider.get("added_in", {}).get(symbol):
        return tuple(map(int, component.split("."))) >= tuple(map(int, since.split(".")))
    samples = provider.get("upstream")
    if not samples or component not in samples["versions"] or symbol not in samples["listed"]:
        return None
    return samples["listed"][symbol][samples["versions"].index(component)] == "1"


def resolve(index, path, symbol, seen=frozenset()):
    path = index["aliases"].get(path, path)
    image = index["images"].get(path)
    if image is None:
        return None
    if symbol in image["exports"]:
        return True
    if (path, symbol) in seen:
        return False
    seen = seen | {(path, symbol)}
    if symbol in image["forwards"]:
        return resolve(index, *image["forwards"][symbol], seen)
    result = False
    for dependency in image["reexports"]:
        found = resolve(index, dependency, symbol, seen)
        if found:
            return True
        if found is None:
            result = None
    return result


def compare(db, files, observations):
    writer = csv.writer(sys.stdout)
    fields = [
        "present",
        "absent",
        "unresolved",
        "unmodeled",
        "true_present",
        "true_absent",
        "predicted_present_but_absent",
        "predicted_absent_but_present",
    ]
    writer.writerow(["macos", "build", "cache_arch", "provider", "candidates", *fields])
    for file in files:
        index = read(file)
        build = index["build"]
        arch = CACHE_ARCH.get(index["arch"], index["arch"])
        # Apply the Apple silicon component version to both caches to test the Intel hypothesis.
        components = db["builds"].get(build, {}).get("components", {})
        for image in index["images"].values():
            image["exports"] = set(image["exports"])
        if observations is not None:
            sample = observations.setdefault(build, {})
            if index["arch"] in sample:
                raise ValueError(f"duplicate index for {build} {index['arch']}")
            sample[index["arch"]] = {}
        for path, provider in db["providers"].items():
            counts = Counter()
            symbols = provider["architectures"][arch]["symbols"]
            states = []
            for symbol in symbols:
                found = resolve(index, path, symbol)
                states.append({True: "1", False: "0", None: "?"}[found])
                if found is None:
                    counts["unresolved"] += 1
                    continue
                counts["present" if found else "absent"] += 1
                predicted = estimate(provider, symbol, components.get(path))
                if predicted is None:
                    counts["unmodeled"] += 1
                elif predicted == found:
                    counts["true_present" if found else "true_absent"] += 1
                else:
                    counts[
                        "predicted_absent_but_present" if found else "predicted_present_but_absent"
                    ] += 1
            if observations is not None:
                sample[index["arch"]][path] = "".join(states)
            writer.writerow(
                [
                    index["version"],
                    build,
                    index["arch"],
                    path,
                    len(symbols),
                    *(counts[k] for k in fields),
                ]
            )
        del index


def lookup(db, build, arch, path, symbol, observations=None):
    provider = db["providers"][path]
    inventory = provider["architectures"][arch]
    release = db["builds"].get(build, {})
    component = release.get("components", {}).get(path)
    sdk = inventory["sdk"]
    bits = sdk["listed"].get(symbol, "")
    in_stub = symbol in inventory["symbols"]
    observed = {}
    if observations and in_stub:
        for cache_arch, providers in observations.get(build, {}).items():
            if CACHE_ARCH.get(cache_arch, cache_arch) == arch:
                state = providers[path][inventory["symbols"].index(symbol)]
                observed[cache_arch] = {"1": True, "0": False, "?": None}[state]
    return {
        "macos": release.get("macos"),
        "build": build,
        "arch": arch,
        "provider": path,
        "symbol": symbol,
        "in_stub": in_stub,
        "runtime_exports": observed,
        "listed_by_open_sdk": [v for v, bit in zip(sdk["versions"], bits) if bit == "1"],
        "apple_silicon_component": component,
        "upstream_added_in": provider.get("added_in", {}).get(symbol),
        "upstream_estimate": estimate(provider, symbol, component)
        if arch == "arm64" and in_stub
        else None,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--lookup", nargs=4, metavar=("BUILD", "ARCH", "INSTALL_NAME", "SYMBOL"))
    mode.add_argument("--compare", nargs="+", type=Path, metavar="INDEX")
    parser.add_argument(
        "--private", type=Path, help="local observations to write with --compare or read with --lookup"
    )
    args = parser.parse_args()
    database = read(args.database)
    digest = hashlib.sha256(args.database.read_bytes()).hexdigest()
    if args.compare:
        observations = {} if args.private else None
        compare(database, args.compare, observations)
        if args.private:
            data = json.dumps({"database_sha256": digest, "observations": observations}, sort_keys=True)
            args.private.write_bytes(gzip.compress(data.encode(), mtime=0))
    else:
        observations = None
        if args.private:
            data = read(args.private)
            if data["database_sha256"] != digest:
                parser.error("private observations refer to a different database")
            observations = data["observations"]
        print(json.dumps(lookup(database, *args.lookup, observations), indent=2))
