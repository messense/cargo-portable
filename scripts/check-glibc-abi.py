#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyelftools==0.33"]
# ///
"""Compare numeric GLIBC exports of generated stubs with a matching runtime."""

import argparse
from collections import Counter
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cabi.glibc_comparison import binding_note


def read(path):
    from elftools.elf.elffile import ELFFile
    from cabi import bsd

    def untyped(port, lib, name):
        raise ValueError(f'{path}: untyped export {name}')

    with path.open('rb') as stream:
        elf = ELFFile(stream)
        if elf['e_type'] != 'ET_DYN':
            raise ValueError(f'{path}: expected a shared library')
        dynamic = elf.get_section_by_name('.dynamic')
        if not dynamic or not elf.get_section_by_name('.gnu.version_d'):
            raise ValueError(f'{path}: expected a versioned shared library')
        names = [tag.soname for tag in dynamic.iter_tags('DT_SONAME')]
        if len(names) != 1:
            raise ValueError(f'{path}: expected one DT_SONAME')
        identity = elf['e_machine'], elf.elfclass, elf.little_endian, names[0]
        symbols = bsd.exports(elf, path.parent, path.name, untyped, versioned=True)
        # Absolute version-node markers are not ABI definitions in .abilist.
        exports = {(e.name, e.version): e for e in symbols
                   if e.name != e.version and re.fullmatch(r'GLIBC_\d+\.\d+(?:\.\d+)?', e.version or '')}
        section = elf.get_section_by_name('.note.gnu.build-id')
        build_id = next((note['n_desc'] for note in section.iter_notes()
                         if note['n_type'] == 'NT_GNU_BUILD_ID'), None) if section else None
        return identity, exports, build_id


def differences(stub, runtime):
    defaults = {e.name for e in runtime.values() if e.default}
    for key in sorted(stub.keys() | runtime.keys()):
        a, b = stub.get(key), runtime.get(key)
        if a is None or b is None:
            yield 'runtime-only' if a is None else 'stub-only', key
            continue
        if (a.kind, a.size) != (b.kind, b.size):
            yield 'type/size', key
        if a.default != b.default:
            yield 'compat-only' if a.name not in defaults else 'default', key
        if a.weak != b.weak:
            yield 'binding', key


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stubs', type=Path, help='generated glibc sysroot directory')
    parser.add_argument('runtime', type=Path, help='directory containing the corresponding real DSOs')
    parser.add_argument('--verbose', action='store_true', help='list all differences and annotate known bindings')
    args = parser.parse_args()
    different = False
    files = sorted(p for p in args.stubs.glob('*.so.*') if not p.name.startswith('libgcc_s.'))
    if not (args.stubs / 'libc.so.6').is_file():
        parser.error('expected a generated Linux glibc sysroot containing libc.so.6')
    for path in files:
        try:
            identity, stub, _ = read(path)
            other, runtime, build_id = read(args.runtime / path.name)
        except (OSError, ValueError) as err:
            parser.error(str(err))
        if identity != other:
            parser.error(f'{path.name}: mismatched libraries: {identity} vs {other}')
        counts = Counter()
        for issue, key in differences(stub, runtime):
            counts[issue] += 1
            if args.verbose:
                note = binding_note(build_id, stub[key], runtime[key]) if issue == 'binding' else None
                suffix = f' [known: {note}]' if note else ''
                print(f'{path.name} {issue}: {stub.get(key)} -> {runtime.get(key)}{suffix}')
        print(f'{path.name}: {len(stub)} stub, {len(runtime)} runtime; {dict(counts)}')
        different |= bool(counts)
    return int(different)


if __name__ == '__main__':
    sys.exit(main())
