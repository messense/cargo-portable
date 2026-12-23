"""Pinned source inputs shared by the CABI generators."""

from pathlib import Path
import runpy

HERE = Path(__file__).resolve().parent
SCRIPTS = HERE.parent
DATA = SCRIPTS.parent / 'crates/cross-sysroot/data'
fetch_any = runpy.run_path(str(SCRIPTS / 'build-header-pack.py'))['fetch_any']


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
