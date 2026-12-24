"""Extract NetBSD ABI snapshots from official base sets.

For local sets use --mirror file:///path/to/mirror containing NetBSD-X.Y/.
Verify each set against the port's SHA512 before adding its SHA256 pin.
"""

import re

from . import bsd
from .codec import Library

ARCHIVE = 'https://archive.netbsd.org/pub/NetBSD-archive'
CDN = 'https://cdn.netbsd.org/pub/NetBSD'
MIPS = 'evbmips-mips64el'
PORTS = {
    'amd64': ('x86_64-netbsd-none', 'EM_X86_64'),
    'i386': ('x86-netbsd-none', 'EM_386'),
    'evbarm-aarch64': ('aarch64-netbsd-none', 'EM_AARCH64'),
    'evbarm-aarch64eb': ('aarch64_be-netbsd-none', 'EM_AARCH64'),
    'evbarm-earmv6hf': ('armv6-netbsd-eabihf', 'EM_ARM'),
    'evbarm-earmv7hf': ('armv7-netbsd-eabihf', 'EM_ARM'),
    MIPS: ('mipsel-netbsd-eabi', 'EM_MIPS'),
    'evbppc': ('powerpc-netbsd-eabihf', 'EM_PPC'),
    'riscv-riscv64': ('riscv64-netbsd-none', 'EM_RISCV'),
    'sparc64': ('sparc64-netbsd-none', 'EM_SPARCV9'),
}
LIBS = {'c', 'm', 'pthread', 'util', 'execinfo', 'rt', 'ld'}
NATIVE = re.compile(r'(?:usr/)?lib/lib(\w+)\.so(?:\.\d+){2,3}|libexec/ld\.elf_so')
O32 = re.compile(r'usr/lib/o32/lib(\w+)\.so(?:\.\d+){2,3}|libexec/ld\.elf_so-o32')


def untyped(port, lib, name):
    # Assembly entry points and aliases lack ELF function annotations.
    if lib == 'c' and ((port == 'sparc64' and name == '_mcount')
                       or (port.startswith('evbarm-aarch64') and name == '__mcount')
                       or (port == MIPS and name in ('ffsl', 'htonl', 'htons', 'index',
                                                     'ntohl', 'ntohs', 'rindex'))):
        return 'STT_FUNC'
    # Section boundaries, CRT hooks, internal brk state and restartable sequences.
    if name in ('__bss_start__', '_bss_end__', '__bss_end__', '__end__', '_end',
                '_init', '_fini', '__curbrk', '__minbrk', 'pthread__lock_ras_start',
                'pthread__lock_ras_end'):
        return None
    raise ValueError(f'{port}/{lib}: review untyped export {name}')


def snapshot(data, port):
    pattern = O32 if port == MIPS else NATIVE
    libs = bsd.libraries(data, pattern, LIBS, port, PORTS[port][1])
    result = {}
    for lib, elf in libs.items():
        if elf.little_endian != (port not in ('evbarm-aarch64eb', 'evbppc', 'sparc64')):
            raise ValueError(f'{port}/{lib}: unexpected byte order')
        if port == MIPS:
            # Elf_MIPS_ABIFlags_v0.fp_abi == Val_GNU_MIPS_ABI_FP_SOFT.
            flags = elf.get_section_by_name('.MIPS.abiflags')
            if elf.elfclass != 32 or elf['e_flags'] & 0xf000 != 0x1000 or not flags or flags.data()[7] != 3:
                raise ValueError(f'{port}/{lib}: expected O32 soft float')
        result[lib] = Library(
            bsd.soname(elf, port, lib, 'ld.elf_so'),
            bsd.exports(elf, port, lib, untyped),
        )
    return result


def generate(mirrors):
    def source(path):
        match = re.fullmatch(r'NetBSD-(\d+)\.(\d+)/([\w-]+)/binary/sets/(base(?:32)?\.(?:tgz|tar\.xz))', path)
        if not match:
            raise ValueError(f'invalid NetBSD set: {path}')
        major, minor, port, filename = match.groups()
        release = (int(major), int(minor), 0)
        if filename.startswith('base32.') != (port == MIPS and release >= (11, 0, 0)):
            raise ValueError(f'wrong NetBSD set: {path}')
        defaults = [ARCHIVE if release == (10, 1, 0) else CDN]
        return mirrors or defaults, port, (PORTS[port][0], release)

    return bsd.generate('netbsd', source, snapshot)
