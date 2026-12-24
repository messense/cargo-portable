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
from cabi.glibc_references import expected_differences, references
from cabi.gnu import DATA_ALIASES

KNOWN_ALIASES = {alias: target for pairs in DATA_ALIASES.values() for alias, target in pairs.items()}


def _object_addresses(elf):
    from elftools.elf.sections import SymbolTableSection

    dynsym = elf.get_section_by_name('.dynsym')
    versym = elf.get_section_by_name('.gnu.version')
    verdef = elf.get_section_by_name('.gnu.version_d')
    if not isinstance(dynsym, SymbolTableSection) or not versym or not verdef:
        return {}
    versions = {}
    for ver, aux in verdef.iter_versions():
        if ver['vd_flags'] == 0:
            versions[ver['vd_ndx']] = next(aux).name
    addrs = {}
    for index, sym in enumerate(dynsym.iter_symbols()):
        shndx = sym['st_shndx']
        if not isinstance(shndx, int) or sym['st_info']['type'] not in ('STT_OBJECT', 'STT_TLS'):
            continue
        if sym['st_info']['bind'] not in ('STB_GLOBAL', 'STB_WEAK') or sym['st_size'] == 0:
            continue
        raw = versym.get_symbol(index)['ndx']
        version = versions.get(raw & 0x7fff, '')
        if sym.name != version and re.fullmatch(r'GLIBC_\d+\.\d+(?:\.\d+)?', version):
            addrs[sym.name, version] = shndx, sym['st_value']
    return addrs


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
        symbols = bsd.exports(elf, path.parent, path.name, untyped, versioned=True, metadata=False)
        addrs = _object_addresses(elf)
        # Absolute version-node markers are not ABI definitions in .abilist.
        exports = {}
        for e in symbols:
            if e.name == e.version or not re.fullmatch(r'GLIBC_\d+\.\d+(?:\.\d+)?', e.version or ''):
                continue
            key = e.name, e.version
            if key in exports:
                raise ValueError(f'{path}: duplicate export {key}')
            exports[key] = e
        section = elf.get_section_by_name('.note.gnu.build-id')
        build_id = next((note['n_desc'] for note in section.iter_notes()
                         if note['n_type'] == 'NT_GNU_BUILD_ID'), None) if section else None
        return identity, exports, addrs, build_id


def differences(stub, runtime, stub_addrs=None, runtime_addrs=None):
    defaults = {e.name for e in runtime.values() if e.default}
    stub_addrs = stub_addrs or {}
    runtime_addrs = runtime_addrs or {}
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
        if key in stub_addrs and key in runtime_addrs:
            stub_peers = {other for other, addr in stub_addrs.items()
                          if other != key and other in runtime_addrs and addr == stub_addrs[key]}
            target = KNOWN_ALIASES.get(key[0])
            runtime_targets = {other for other, addr in runtime_addrs.items()
                               if other[0] == target and other in stub_addrs and addr == runtime_addrs[key]}
            required = {(target, key[1])} if (target, key[1]) in runtime_targets else runtime_targets
            if (any(runtime_addrs[other] != runtime_addrs[key] for other in stub_peers)
                    or not required <= stub_peers):
                yield 'alias', key


def compare(pairs, verbose, expected=None):
    different = False
    remaining = set(expected or ())
    total = 0
    for path, reference in pairs:
        identity, stub, stub_addrs, _ = read(path)
        other, runtime, runtime_addrs, build_id = read(reference)
        if identity != other:
            raise ValueError(f'{path.name}: mismatched libraries: {identity} vs {other}')
        total += 1
        counts = Counter()
        for issue, key in differences(stub, runtime, stub_addrs, runtime_addrs):
            counts[issue] += 1
            delta = build_id, issue, stub.get(key), runtime.get(key)
            known = delta in remaining
            if known:
                remaining.remove(delta)
            else:
                different = True
            if verbose or (expected is not None and not known):
                note = binding_note(build_id, stub[key], runtime[key]) if issue == 'binding' else None
                suffix = f' [known: {note}]' if note else ''
                prefix = 'unexpected ' if expected is not None and not known else ''
                print(f'{prefix}{path.name} {issue}: {stub.get(key)} -> {runtime.get(key)}{suffix}')
        print(f'{path.name}: {len(stub)} stub, {len(runtime)} runtime; {dict(counts)}')
    if expected is not None:
        for build, issue, a, b in sorted(remaining, key=str):
            print(f'no longer observed: {build} {issue}: {a} -> {b}')
        print(f'{total} libraries, {len(expected) - len(remaining)} expected differences observed')
    return int(different or bool(remaining))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stubs', nargs='?', type=Path, help='generated glibc sysroot directory')
    parser.add_argument('runtime', nargs='?', type=Path, help='directory containing the corresponding real DSOs')
    parser.add_argument('--pinned', type=Path, metavar='CARGO_PORTABLE',
                        help='generate and compare the CI matrix against exact expected differences')
    parser.add_argument('--verbose', action='store_true', help='list all differences and annotate known bindings')
    args = parser.parse_args()
    try:
        if args.pinned:
            if args.stubs or args.runtime:
                parser.error('--pinned takes no sysroot or runtime directory')
            return compare(references(args.pinned), args.verbose, expected_differences())
        if not args.stubs or not args.runtime:
            parser.error('provide both stubs and runtime, or --pinned CARGO_PORTABLE')
        if not (args.stubs / 'libc.so.6').is_file():
            parser.error('expected a generated Linux glibc sysroot containing libc.so.6')
        files = sorted(p for p in args.stubs.glob('*.so.*') if not p.name.startswith('libgcc_s.'))
        return compare(((p, args.runtime / p.name) for p in files), args.verbose)
    except (OSError, ValueError) as err:
        parser.error(str(err))


if __name__ == '__main__':
    sys.exit(main())
