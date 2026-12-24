#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyelftools==0.33", "pytsk3==20261210"]
# ///
"""Regenerate pinned ABI snapshots. GNU includes both Linux and Hurd."""

import argparse
from importlib import import_module
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cabi import DATA
from cabi.codec import encode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', choices=('gnu', 'freebsd', 'netbsd', 'openbsd'))
    parser.add_argument('--check', action='store_true', help='compare bytes with the checked-in snapshots without writing')
    parser.add_argument('--mirror', action='append', help='alternate source URL, including file:// (repeatable)')
    args = parser.parse_args()
    # GNU regeneration and the offline contract tests need only the standard library.
    source = import_module(f'cabi.{args.source}')
    changed = []
    for family, snapshots in source.generate(args.mirror).items():
        path = DATA / f'{family}.cabi'
        data = encode(family, snapshots)
        if args.check:
            if not path.is_file() or path.read_bytes() != data:
                changed.append(path.name)
        else:
            path.write_bytes(data)
        print(f'{path.name}: {len(snapshots)} snapshots, {len(data)} bytes')
    if changed:
        raise SystemExit(f"snapshots differ: {', '.join(changed)}")


if __name__ == '__main__':
    main()
