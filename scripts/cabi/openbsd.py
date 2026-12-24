"""Extract OpenBSD ABI snapshots from official base sets.

Use --mirror file:///path/to/OpenBSD with the same release/port layout.
The pins in openbsd.sha256 come from each release/port's SHA256 file.
"""

import re

from . import bsd
from .codec import Library

# OpenBSD distribution directory -> bsd::abilists_target key and ELF machine.
PORTS = {
    'amd64': ('x86_64-openbsd-none', 'EM_X86_64'),
    'arm64': ('aarch64-openbsd-none', 'EM_AARCH64'),
    'i386': ('x86-openbsd-none', 'EM_386'),
    'macppc': ('powerpc-openbsd-eabihf', 'EM_PPC'),
    'powerpc64': ('powerpc64-openbsd-none', 'EM_PPC64'),
    'riscv64': ('riscv64-openbsd-none', 'EM_RISCV'),
    'sparc64': ('sparc64-openbsd-none', 'EM_SPARCV9'),
}
LIBS = {'c', 'm', 'pthread', 'util', 'execinfo', 'ld'}
NATIVE = re.compile(r'usr/lib/lib(\w+)\.so\.\d+\.\d+|usr/libexec/ld\.so')


def untyped(port, lib, name):
    # Skip linker boundaries but keep SPARC's assembly profiling entry point.
    if name in ('__bss_start', '__data_start', '_edata', '_end'):
        return None
    if (port, lib, name) == ('sparc64', 'c', '_mcount'):
        return 'STT_FUNC'
    raise ValueError(f'{port}/{lib}: review untyped export {name}')


def snapshot(data, port):
    libs = bsd.libraries(data, NATIVE, LIBS, port, PORTS[port][1])
    # OpenBSD bumps soname versions often; its loader resolves lib<name>.so.
    return {
        lib: Library(
            'ld.so' if lib == 'ld' else f'lib{lib}.so',
            bsd.exports(elf, port, lib, untyped),
        )
        for lib, elf in libs.items()
    }


def generate(mirrors):
    mirrors = mirrors or ['https://cdn.openbsd.org/pub/OpenBSD']

    def source(path):
        release, port, filename = path.split('/')
        major, minor = map(int, release.split('.'))
        if filename != f'base{major}{minor}.tgz':
            raise ValueError(f'invalid OpenBSD set: {path}')
        return mirrors, port, (PORTS[port][0], (major, minor, 0))

    return bsd.generate('openbsd', source, snapshot)
