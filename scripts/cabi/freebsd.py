"""Extract FreeBSD ABI snapshots from release sets and ARM images.

Use --mirror file:///path/to/old-releases for local sets. Pins come from
MANIFEST for tarballs and CHECKSUM.SHA256-*GENERICSD for ARM images.
One expanded ARM image needs 5 GiB of temporary space. No mounts required.
"""

import io
import lzma
from pathlib import Path
import re
import shutil
import struct
import tempfile

import pytsk3

from . import bsd, fetch, pins
from .codec import Library

PORTS = {
    'amd64/amd64': ('x86_64-freebsd-none', 'EM_X86_64'),
    'arm/armv7': ('arm-freebsd-eabihf', 'EM_ARM'),
    'arm64/aarch64': ('aarch64-freebsd-none', 'EM_AARCH64'),
    'i386/i386': ('x86-freebsd-none', 'EM_386'),
    'powerpc/powerpc': ('powerpc-freebsd-eabihf', 'EM_PPC'),
    'powerpc/powerpc64': ('powerpc64-freebsd-none', 'EM_PPC64'),
    'powerpc/powerpc64le': ('powerpc64le-freebsd-none', 'EM_PPC64'),
    'riscv/riscv64': ('riscv64-freebsd-none', 'EM_RISCV'),
}
COMPAT = {'amd64/amd64': 'i386/i386', 'powerpc/powerpc64': 'powerpc/powerpc'}
LIBS = {'m', 'stdthreads', 'thr', 'c', 'dl', 'rt', 'ld', 'util', 'execinfo',
        'geom', 'kvm', 'memstat', 'devstat', 'procstat'}
NATIVE = re.compile(r'(?:usr/)?lib/lib(\w+)\.so\.\d+|libexec/ld-elf\.so\.1|libexec/(?P<ld32>ld-elf32\.so\.1)')
LIB32 = re.compile(r'usr/lib32/lib(\w+)\.so\.\d+')


def arm_files(data):
    # GENERICSD: the second MBR slice contains a BSD disklabel in sector
    # one. Its first partition is the UFS root, relative to the slice.
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / 'arm.img'
        with lzma.open(io.BytesIO(data)) as src, path.open('w+b') as image:
            shutil.copyfileobj(src, image, 1024 * 1024)
            image.seek(0)
            start = struct.unpack_from('<I', image.read(512), 470)[0]
            image.seek((start + 1) * 512)
            root = start + struct.unpack_from('<I', image.read(512), 152)[0]
        fs = pytsk3.FS_Info(pytsk3.Img_Info(str(path)), offset=root * 512)
        for directory in ('lib', 'usr/lib', 'libexec'):
            for entry in fs.open_dir(path='/' + directory):
                if not entry.info.meta or entry.info.meta.type != pytsk3.TSK_FS_META_TYPE_REG:
                    continue
                name = entry.info.name.name.decode(errors='surrogateescape')
                yield f'{directory}/{name}', lambda e=entry: e.read_random(0, e.info.meta.size)


def untyped(port, lib, name):
    # Linker-set boundaries, RISC-V global pointer and PowerPC CRT hook.
    if name in ('__start_set_kvm_arch', '__stop_set_kvm_arch', '__global_pointer$', '_fini'):
        return None
    raise ValueError(f'{port}/{lib}: review untyped export {name}')


def snapshot(files, port):
    result = {}
    for lib, raw in files.items():
        elf = bsd.elf_file(raw, port, lib, PORTS[port][1])
        if elf.little_endian != (port not in ('powerpc/powerpc', 'powerpc/powerpc64')):
            raise ValueError(f'{port}/{lib}: unexpected byte order')
        if port == 'arm/armv7' and not elf['e_flags'] & 0x400:
            raise ValueError(f'{port}/{lib}: expected hard float')
        result[lib] = Library(
            bsd.soname(elf, port, lib, 'ld-elf.so.1'),
            bsd.exports(elf, port, lib, untyped, versioned=True),
        )
    return result


def generate(mirrors):
    mirrors = mirrors or ['https://archive.freebsd.org/old-releases']
    remaining = pins('freebsd')

    def read(path):
        return fetch(mirrors, path, remaining.pop(path))

    cells = {}
    for major in (13, 14, 15):
        release = (major, 0, 0)
        required = LIBS if major < 15 else LIBS | {'sys'}
        for port, (key, _) in PORTS.items():
            if major == 13 and port != 'amd64/amd64':
                continue
            if major >= 15 and port in COMPAT.values():
                continue
            prefix = f'{port}/{major}.0-RELEASE'
            child = COMPAT.get(port) if major >= 15 else None
            if port == 'arm/armv7':
                path = f'{port}/ISO-IMAGES/{major}.0/FreeBSD-{major}.0-RELEASE-arm-armv7-GENERICSD.img.xz'
                entries = arm_files(read(path))
            else:
                entries = bsd.tar_files(read(f'{prefix}/base.txz'))
            files = bsd.select_libraries(entries, NATIVE, required | {'ld32'} if child else required, port)
            if child:
                # No native i386 or powerpc sets in 15. The 32-bit loader
                # ships in the parent's base set, not in lib32.
                entries = bsd.tar_files(read(f'{prefix}/lib32.txz'))
                compat = bsd.select_libraries(entries, LIB32, required - {'ld'}, child)
                compat['ld'] = files.pop('ld32')
                cells[PORTS[child][0], release] = snapshot(compat, child)
            cells[key, release] = snapshot(files, port)
    if remaining:
        raise ValueError(f'unused FreeBSD sets: {sorted(remaining)}')
    return {'freebsd': cells}
