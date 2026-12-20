#!/usr/bin/env python3
"""Summarize libSystem transitions in paired private runtime indexes."""

import argparse
from collections import Counter, defaultdict
from pathlib import Path

from inspect_db import CACHE_ARCH, read, resolve

LIBSYSTEM = "/usr/lib/libSystem.B.dylib"


def classify(states):
    if all(states):
        return "always present"
    if not any(states):
        return "never observed"
    if not all(states[states.index(True) :]):
        return "disappeared"
    return "added"


def summarize(database, files):
    inventory = read(database)["providers"][LIBSYSTEM]["architectures"]
    arm = set(inventory["arm64"]["symbols"])
    intel = set(inventory["x86_64"]["symbols"])
    samples = defaultdict(dict)
    for path in files:
        index = read(path)
        version = tuple(map(int, index["version"].split(".")))
        sample = samples[version, index["build"]]
        arch = index["arch"]
        if arch in sample:
            raise ValueError(f"duplicate {arch} cache: {path}")
        names = inventory[CACHE_ARCH.get(arch, arch)]["symbols"]
        for image in index["images"].values():
            image["exports"] = set(image["exports"])
        sample[arch] = {name: resolve(index, LIBSYSTEM, name) for name in names}
        del index

    # A missing cache is not evidence of absence. Keep all Intel variants as
    # independent observations; a disagreement disqualifies a shared floor.
    ordered = sorted(samples)
    if len(ordered) < 2 or len({v for v, _ in ordered}) != len(ordered):
        raise ValueError("expected at least two releases, one build per version")
    for key in ordered:
        if not {"arm64e", "x86_64"} <= samples[key].keys():
            raise ValueError(f"incomplete architecture pair for {key[1]}")

    totals = Counter()
    additions = Counter()
    for scope, names in [("both", arm & intel), ("arm64", arm - intel), ("x86_64", intel - arm)]:
        for name in names:
            observations = [
                {d[name] for d in samples[key].values() if name in d} for key in ordered
            ]
            if any(None in values for values in observations):
                totals[scope, "unresolved"] += 1
            elif any(len(values) > 1 for values in observations):
                totals[scope, "architecture mismatch"] += 1
            else:
                states = [True in values for values in observations]
                status = classify(states)
                totals[scope, status] += 1
                if status == "added" and scope == "both":
                    additions[ordered[states.index(True)]] += 1

    for (scope, status), count in sorted(totals.items()):
        print(f"{scope}: {status}: {count}")
    print("First observed shared additions (not inferred deployment floors):")
    for version, build in ordered:
        print(".".join(map(str, version)), build, additions[version, build])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("indexes", nargs="+", type=Path)
    args = parser.parse_args()
    summarize(args.database, args.indexes)
