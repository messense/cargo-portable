#!/usr/bin/env python3
"""Verify the glibc runtime downloads, or regenerate pins after changing URLs."""

import argparse
import hashlib
import json

import sources

MANIFEST = sources.ROOT / "crates/cross-sysroot/src/glibc/runtime.json"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--update",
        metavar="SPEC",
        action="append",
        default=[],
        help="recompute SHA-256 for this exact target spec only (repeatable)",
    )
    args = parser.parse_args()
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    for spec in args.update or manifest:
        if spec not in manifest:
            parser.error(f"unknown runtime: {spec}")
        for package in manifest[spec]:
            if args.update:
                data = sources.fetch(package["url"], allow_unpinned=True)
                package["sha256"] = hashlib.sha256(data).hexdigest()
            else:
                sources.fetch(package["url"], package["sha256"])
    if args.update:
        MANIFEST.write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )


if __name__ == "__main__":
    main()
