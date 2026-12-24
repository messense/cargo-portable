"""Pinned source inputs shared by the CABI generators."""

from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
SCRIPTS = HERE.parent
DATA = SCRIPTS.parent / 'crates/cross-sysroot/data'

sys.path.insert(0, str(SCRIPTS))
from sources import fetch_any


def pins(source):
    result = {}
    for line in (HERE / f'{source}.sha256').read_text().splitlines():
        digest, path = line.split()
        if path in result:
            raise ValueError(f'duplicate {source} source: {path}')
        result[path] = digest
    return result


def fetch(mirrors, path, digest):
    return fetch_any([f"{base.rstrip('/')}/{path}" for base in mirrors], digest)
