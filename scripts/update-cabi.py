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
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cabi import DATA
from cabi.codec import encode, unpack

SOURCES = ('gnu', 'freebsd', 'netbsd', 'openbsd', 'illumos', 'haiku')


def _same_payload(existing: Path, expected: bytes) -> bool:
    if not existing.is_file():
        return False
    try:
        return unpack(existing.read_bytes()) == unpack(expected)
    except (ValueError, zlib.error):
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', choices=SOURCES)
    parser.add_argument('--check', action='store_true', help='compare unpacked wire bytes with the checked-in snapshots without writing')
    parser.add_argument('--mirror', action='append', help='alternate source URL, including file:// (repeatable)')
    args = parser.parse_args()
    # GNU, illumos, Haiku, and the offline contract tests need only the standard library.
    source = import_module(f'cabi.{args.source}')
    changed = []
    for family, snapshots in source.generate(args.mirror).items():
        path = DATA / f'{family}.cabi'
        data = encode(family, snapshots)
        same = _same_payload(path, data)
        if args.check:
            if not same:
                changed.append(path.name)
        elif not same:
            path.write_bytes(data)
        size = path.stat().st_size if same else len(data)
        print(f'{path.name}: {len(snapshots)} snapshots, {size} bytes')
    if extra := getattr(source, 'extra_files', None):
        for path, content in extra(args.mirror).items():
            same = path.is_file() and path.read_bytes() == content
            if args.check:
                if not same:
                    changed.append(path.name)
            elif not same:
                path.write_bytes(content)
    if changed:
        raise SystemExit(f"snapshots differ: {', '.join(changed)}")


if __name__ == '__main__':
    main()
