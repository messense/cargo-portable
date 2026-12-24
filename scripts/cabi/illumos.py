"""Generate illumos.cabi from the pinned illumos sysroot and source mapfiles."""

from collections import defaultdict
from dataclasses import replace
import gzip
import io
from pathlib import Path
import re
import runpy
import struct
import tarfile

from . import SCRIPTS, fetch
from .codec import Export, Library
from sources import ILLUMOS_SYSROOT_SHA256, ILLUMOS_SYSROOT_URL, fetch_any

ARM = runpy.run_path(str(SCRIPTS / 'illumos-arm64.py'))

MAP_URL = (
    'https://raw.githubusercontent.com/illumos/illumos-gate/'
    'e0b4275f346eda86b39157cd7dd3cc889a1f6988/usr/src/lib/libc/port/mapfile-vers'
)
MAP_SHA256 = '5991dc5d376e2a42ed846658f74c798b42d2c06a7d51692d9b04f674cbcc8eca'

# Libraries rustc and common C build scripts link on illumos and Solaris.
# libgcc_s comes from the GCC unwinder ABI instead.
LIBS = [
    'libc.so.1', 'libm.so.2', 'libsocket.so.1', 'libnsl.so.1', 'libresolv.so.2',
    'librt.so.1', 'libposix4.so.1', 'libpthread.so.1', 'libdl.so.1', 'libumem.so.1',
    'libsendfile.so.1', 'liblgrp.so.1', 'libkstat.so.1', 'libxnet.so.1', 'libssp.so.0',
]

SHT_DYNSYM, SHT_VERDEF, SHT_VERSYM = 11, 0x6FFFFFFD, 0x6FFFFFFF
STT_OBJECT, STT_FUNC = 1, 2
SHN_UNDEF = 0
RELEASE = (0, 0, 0)


def _cstr(data: bytes, offset: int) -> str:
    return data[offset:data.index(b'\0', offset)].decode()


def _stem(soname: str) -> str:
    if not soname.startswith('lib') or '.so.' not in soname:
        raise ValueError(f'unexpected illumos soname: {soname}')
    return soname.split('.so.', 1)[0].removeprefix('lib')


def _read_source(mirrors, filename: str, url: str, digest: str) -> bytes:
    if mirrors:
        return fetch(mirrors, filename, digest)
    return fetch_any([url], digest)


def _elf_exports(data: bytes) -> list[Export]:
    """Read global/weak functions and objects from a little-endian ELF64 DSO.

    Do not mark STV_PROTECTED: Sun's mapfiles mark most libc functions
    protected while non-PIE executables still take their PLT addresses, which
    GNU-flavor lld rejects on protected stub functions.
    """
    if data[:6] != b'\x7fELF\x02\x01':
        raise ValueError('expected a little-endian ELF64 shared library')
    (shoff,) = struct.unpack_from('<Q', data, 0x28)
    shentsize, shnum = struct.unpack_from('<HH', data, 0x3A)
    secs = [struct.unpack_from('<IIQQQQIIQQ', data, shoff + i * shentsize) for i in range(shnum)]
    by_type = {s[1]: s for s in secs}
    dynsym, verdef, versym = by_type[SHT_DYNSYM], by_type[SHT_VERDEF], by_type[SHT_VERSYM]

    versions = {}
    strtab = secs[verdef[6]][4]
    off = verdef[4]
    for _ in range(verdef[7]):
        _, _, ndx, _, _, aux, nxt = struct.unpack_from('<HHHHIII', data, off)
        versions[ndx] = _cstr(data, strtab + struct.unpack_from('<I', data, off + aux)[0])
        off += nxt

    strtab = secs[dynsym[6]][4]
    by_name: dict[str, Export] = {}
    co_located: dict[tuple[int, int, int], list[str]] = defaultdict(list)
    for i in range(dynsym[5] // 24):
        name_off, info, _, shndx, val, size = struct.unpack_from('<IBBHQQ', data, dynsym[4] + i * 24)
        bind, kind = info >> 4, info & 0xF
        (ndx,) = struct.unpack_from('<H', data, versym[4] + 2 * i)
        version = versions.get(ndx & 0x7FFF, '')
        name = _cstr(data, strtab + name_off)
        # Index 1 is the library's own name (_DYNAMIC, _etext, etc.). Version
        # markers and filter placeholders are absolute symbols too.
        if (
            bind not in (1, 2)
            or kind not in (STT_OBJECT, STT_FUNC)
            or shndx == SHN_UNDEF
            or ndx & 0x7FFF <= 1
            or name == version
        ):
            continue
        export = Export(
            name,
            kind='D' if kind == STT_OBJECT else 'F',
            size=size if kind == STT_OBJECT else 0,
            weak=bind == 2,
        )
        if name in by_name and by_name[name] != export:
            raise ValueError(f'conflicting illumos definitions for {name}')
        if name not in by_name:
            by_name[name] = export
            if kind == STT_OBJECT and size > 0 and shndx < 0xFF00:
                co_located[shndx, val, size].append(name)

    for bucket in co_located.values():
        if len(bucket) < 2:
            continue
        canonical = min(bucket, key=lambda n: (by_name[n].weak, n))
        for name in bucket:
            if name != canonical:
                by_name[name] = replace(by_name[name], alias=canonical)
    return [by_name[k] for k in sorted(by_name)]


def _sparc_libc(amd64: list[Export], map_source: str) -> list[Export]:
    # Only the standalone ISA conditionals in this pinned map differ between
    # LP64 targets. The loader filters export the same names on both.
    excluded = set()
    sparc = {}
    depth = 0
    arch = None
    for directive, block in re.findall(r'^\$(\w+[^\n]*)\n(.*?)(?=^\$|\Z)', map_source, re.M | re.S):
        if directive == 'endif':
            depth -= 1
            continue
        if directive.startswith('if '):
            depth += 1
            arch = directive[3:]
        elif directive == 'else' and arch == '_x86':
            arch = '_sparc'
        else:
            continue
        if depth != 1 or arch not in ('_sparc', 'sparcv9', 'amd64', '_x86', '!_sparc'):
            continue
        # Nested _x86 branches only describe 32-bit stdio objects. Read
        # each top-level declaration up to the next symbol, not its ASSERTs.
        for name, attrs in re.findall(r'^\t(\w+)\b(.*?)(?=^\t\w|\Z)', block, re.M | re.S):
            if arch in ('amd64', '_x86', '!_sparc'):
                excluded.add(name)
            elif size := re.search(r'SIZE = addrsize\[(\d+)\];', attrs):
                sparc[name] = 8 * int(size[1])
            else:
                size = re.search(r'SIZE = (\d+);', attrs)
                sparc[name] = int(size[1]) if size else None

    merged = {e.name: e for e in amd64 if e.name not in excluded}
    for name, size in sparc.items():
        merged[name] = Export(name, kind='F' if size is None else 'D', size=size or 0)
    concrete = {(e.name, e.kind, e.size) for e in merged.values() if e.kind != 'F' and e.alias is None}
    return [
        replace(e, alias=None)
        if e.alias is not None and (e.alias, e.kind, e.size) not in concrete
        else e
        for _, e in sorted(merged.items())
    ]


def _arm64_snapshot(gate_bytes: bytes) -> dict[str, Library]:
    rev = ARM['REV']
    maps = ARM['MAPS']
    parse_map = ARM['exports']
    root = f'illumos-gate-{rev}/usr/src/'
    wanted = {f'{directory}/mapfile-vers' for directory in maps.values()}
    files = {}
    with tarfile.open(fileobj=io.BytesIO(gate_bytes), mode='r:gz') as tar:
        for member in tar:
            name = member.name.removeprefix(root)
            if name in wanted and member.isfile():
                files[name] = tar.extractfile(member).read().decode()
    libs = {}
    for soname, directory in maps.items():
        symbols = parse_map(files[f'{directory}/mapfile-vers'])
        exports = [
            Export(name, kind='F' if size is None else 'D', size=size or 0)
            for name, size in sorted(symbols.items())
        ]
        libs[_stem(soname)] = Library(soname, exports)
    return libs


def generate(mirrors):
    sysroot = _read_source(
        mirrors,
        Path(ILLUMOS_SYSROOT_URL).name,
        ILLUMOS_SYSROOT_URL,
        ILLUMOS_SYSROOT_SHA256,
    )
    sparc_map = _read_source(mirrors, 'mapfile-vers', MAP_URL, MAP_SHA256).decode()
    arm_gate = _read_source(
        mirrors,
        f"illumos-gate-{ARM['REV']}.tar.gz",
        ARM['URL'],
        ARM['SHA256'],
    )

    amd64_libs = {}
    sparc_libs = {}
    with tarfile.open(fileobj=io.BytesIO(gzip.decompress(sysroot))) as tar:
        for soname in LIBS:
            for directory in ('lib/amd64', 'usr/lib/amd64'):
                try:
                    member = tar.getmember(f'{directory}/{soname}')
                except KeyError:
                    continue
                syms = _elf_exports(tar.extractfile(member).read())
                break
            else:
                raise ValueError(f'{soname} is not in the illumos sysroot')
            stem = _stem(soname)
            amd64_libs[stem] = Library(soname, syms)
            sparc_syms = _sparc_libc(syms, sparc_map) if soname == 'libc.so.1' else syms
            sparc_libs[stem] = Library(soname, sparc_syms)

    return {
        'illumos': {
            ('aarch64', RELEASE): _arm64_snapshot(arm_gate),
            ('amd64', RELEASE): amd64_libs,
            ('sparcv9', RELEASE): sparc_libs,
        }
    }
