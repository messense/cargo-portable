"""Generate linux-gnu.cabi and hurd-gnu.cabi from pinned GNU libc releases.

Refresh the Hurd MiG inputs with build-hurd-pack.py --update-abi first when
changing their source pins. Neither generator needs a target libc build.
"""

from collections import defaultdict
from functools import cache
import io
from pathlib import Path
import re
import runpy
import tarfile
from tempfile import TemporaryDirectory

from . import HERE, SCRIPTS, bindings, compat, fetch, pins
from .codec import Export, Library

HURD = runpy.run_path(str(SCRIPTS / 'build-hurd-pack.py'))
MIRRORS = ['https://mirrors.kernel.org/gnu/glibc', 'https://ftp.gnu.org/gnu/glibc']

# Each entry maps an ABI key to (sysdeps directory, canonical loader SONAME).
# Aliases with stricter Rust floors or alternate loaders (e.g. MIPS R6 NaN2008
# and Vega) are handled by GnuArch in cross-sysroot.
LINUX = {
    'x86_64-linux-gnu': ('x86_64/64', 'ld-linux-x86-64.so.2'),
    'x86_64-linux-gnux32': ('x86_64/x32', 'ld-linux-x32.so.2'),
    'x86-linux-gnu': ('i386', 'ld-linux.so.2'),
    'aarch64-linux-gnu': ('aarch64', 'ld-linux-aarch64.so.1'),
    'aarch64_be-linux-gnu': ('aarch64', 'ld-linux-aarch64_be.so.1'),
    'arm-linux-gnueabi': ('arm/le', 'ld-linux.so.3'),
    'arm-linux-gnueabihf': ('arm/le', 'ld-linux-armhf.so.3'),
    'armeb-linux-gnueabi': ('arm/be', 'ld-linux.so.3'),
    'mips-linux-gnueabihf': ('mips/mips32/fpu', 'ld.so.1'),
    'mipsel-linux-gnueabihf': ('mips/mips32/fpu', 'ld.so.1'),
    'mips64-linux-gnuabi64': ('mips/mips64/n64', 'ld.so.1'),
    'mips64el-linux-gnuabi64': ('mips/mips64/n64', 'ld.so.1'),
    'powerpc-linux-gnueabihf': ('powerpc/powerpc32/fpu', 'ld.so.1'),
    'powerpc64-linux-gnu': ('powerpc/powerpc64/be', 'ld64.so.1'),
    'powerpc64le-linux-gnu': ('powerpc/powerpc64/le', 'ld64.so.2'),
    'sparc-linux-gnu': ('sparc/sparc32', 'ld-linux.so.2'),
    'sparc64-linux-gnu': ('sparc/sparc64', 'ld-linux.so.2'),
    's390x-linux-gnu': ('s390/s390-64', 'ld64.so.1'),
    'riscv64-linux-gnu': ('riscv/rv64', 'ld-linux-riscv64-lp64d.so.1'),
    'riscv32-linux-gnu': ('riscv/rv32', 'ld-linux-riscv32-ilp32d.so.1'),
    'loongarch64-linux-gnu': ('loongarch/lp64', 'ld-linux-loongarch-lp64d.so.1'),
}
HURD_LDSO = {'i686': 'ld.so.1', 'x86_64': 'ld-x86-64.so.1'}
SONAMES = {
    'c': 'libc.so.6',
    'm': 'libm.so.6',
    'resolv': 'libresolv.so.2',
    'pthread': 'libpthread.so.0',
    'dl': 'libdl.so.2',
    'rt': 'librt.so.1',
    'util': 'libutil.so.1',
}
HURD_SONAMES = {
    **SONAMES,
    'c': 'libc.so.0.3',
    'pthread': 'libpthread.so.0.3',
    'machuser': 'libmachuser.so.1',
    'hurduser': 'libhurduser.so.0.3',
}
# Data exports that share storage with glibc's internal definitions so a copy
# relocation exports both names to the executable's dynamic symbol table.
DATA_ALIASES = {
    'c': {
        'environ': '__environ',
        '_environ': '__environ',
        'program_invocation_name': '__progname_full',
        'program_invocation_short_name': '__progname',
        'daylight': '__daylight',
        'timezone': '__timezone',
        'tzname': '__tzname',
        '___brk_addr': '__curbrk',
        'sys_errlist': '_sys_errlist',
        'sys_nerr': '_sys_nerr',
        'sys_siglist': '_sys_siglist',
    },
    'm': {
        'signgam': '__signgam',
    },
}
FLOORS = {'riscv64-linux-gnu': 29, 'riscv32-linux-gnu': 33, 'loongarch64-linux-gnu': 36}
CORE = ('c', 'm', 'ld', 'resolv')


def lists(data, minor):
    """Read ABI lists and alias sources. Before 2.20 some ports lived in ports/."""
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode='r|xz', bufsize=256 * 1024) as archive:
        for member in archive:
            if not member.isfile():
                continue
            path = member.name.removeprefix(f'glibc-2.{minor}/').removeprefix('ports/')
            if path in compat.SOURCES:
                files[path] = archive.extractfile(member).read().decode()
                continue
            if not path.endswith('.abilist') or not path.startswith(
                    ('sysdeps/unix/sysv/linux/', 'sysdeps/mach/hurd/')):
                continue
            path = path.removeprefix('sysdeps/unix/sysv/').removeprefix('sysdeps/mach/')
            path = path.replace('/nptl/', '/')
            if path in files:
                raise ValueError(f'duplicate glibc 2.{minor} list: {path}')
            files[path] = archive.extractfile(member).read().decode()
    return files


def lookup(files, directory, lib):
    name = 'ld' if lib == 'ld' else 'lib' + lib
    path = f'{directory}/{name}.abilist'
    if path in files:
        return files[path]
    # PowerPC64 used -le filenames until 2.29. Never substitute big endian.
    if directory == 'linux/powerpc/powerpc64/le':
        return files[f'linux/powerpc/powerpc64/{name}-le.abilist']
    # Libraries common to ABI variants live in the parent directory.
    if directory.endswith(('/be', '/le', '/fpu', '/n64', '/s390-64')):
        return files[f"{directory.rsplit('/', 1)[0]}/{name}.abilist"]
    raise ValueError(f'missing glibc list: {path}')


# Most facts recur across releases. Intern them while assembling the matrix.
export = cache(Export)


def symbols(text, release, *, linux_target=None, lib=None, aliases=()):
    records = []
    versions = {}
    label = None
    for line in text.splitlines():
        fields = line.split()
        # Up to 2.22 a version header precedes a block of indented records.
        if not line.startswith(' '):
            label, *fields = fields
            if not fields:
                continue
        if label is None:
            raise ValueError(f'missing glibc version: {line}')
        name, kind, *size = fields
        if kind == 'A' or label.startswith('GCC_') or label == 'HURD_CTHREADS_0.3':
            continue
        if not re.fullmatch(r'GLIBC_\d+\.\d+(?:\.\d+)?', label):
            raise ValueError(f'unexpected symbol version: {label}')
        version = tuple(map(int, label[6:].split('.')))
        if version > release:
            continue
        if (kind, len(size)) not in (('F', 0), ('D', 1)):
            raise ValueError(f'unexpected glibc entry: {line}')
        records.append((name, label, kind, int(size[0], 0) if size else 0, version))
        versions.setdefault(name, set()).add(version)
    # .abilist lacks binding and default bits. Resolve defaults before
    # bindings: compatibility versions can have a different binding.
    defaults = {name: max(labels) for name, labels in versions.items()}
    # Both Linux and Hurd need libc_nonshared's DSO-aware wrapper for new links.
    defaults.pop('pthread_atfork', None)
    if linux_target:
        # 32-bit libc acquired libpthread's 2.2 aliases in 2.34. The original
        # 2.1 definitions remain default. Other ports may have only one label.
        for name in ('open64', 'lseek64', 'pread', 'pwrite', 'pread64', 'pwrite64',
                     '__pread64', '__pwrite64'):
            if versions.get(name) == {(2, 1), (2, 2)}:
                defaults[name] = (2, 1)
    if linux_target == 's390x-linux-gnu' and release >= (2, 20, 0):
        # glibc reverted the 2.19 jmp_buf extension in 2.20.
        for name in ('setjmp', '_setjmp', '__sigsetjmp', 'longjmp', '_longjmp',
                     'siglongjmp', '__longjmp_chk', 'getcontext'):
            if defaults.get(name) == (2, 19):
                defaults[name] = (2, 11) if name == '__longjmp_chk' else (2, 2)
    if linux_target:
        for name in compat.compatibility_only(release[1], linux_target, lib, versions):
            defaults.pop(name, None)
        for name in aliases:
            defaults.pop(name, None)
    data_aliases = DATA_ALIASES.get(lib, {})
    concrete = defaultdict(list)
    for name, label, kind, size, _ in records:
        if size and name not in data_aliases:
            concrete[name, kind, size].append(label)
    storage = {}
    for name, label, kind, size, _ in records:
        target = data_aliases.get(name)
        candidates = concrete.get((target, kind, size))
        if not candidates:
            continue
        if label not in candidates and len(candidates) != 1:
            raise ValueError(f'ambiguous storage for {name}@{label}: {target} {candidates}')
        owner = (target, label if label in candidates else candidates[0])
        storage[name, label] = storage[owner] = owner
    result = []
    for name, label, kind, size, version in records:
        default = version == defaults.get(name)
        weak = linux_target is not None and bindings.weak(
            linux_target, release[1], lib, name, kind, default)
        result.append(export(name, label, kind, size, weak=weak, default=default,
                             storage=storage.get((name, label))))
    return result


def linux_snapshots(files, minor):
    libraries = CORE + (('pthread', 'dl', 'rt', 'util') if minor < 34 else ())
    snapshots = {}
    for target, (directory, ldso) in LINUX.items():
        if minor < FLOORS.get(target, 17):
            continue
        # The first ELFv2 lists shipped in 2.19 with a 2.17 baseline.
        if target == 'powerpc64le-linux-gnu' and minor < 19:
            continue
        first = 17 if target == 'powerpc64le-linux-gnu' and minor == 19 else minor
        for pin in range(first, minor + 1):
            release = (2, pin, 0)
            snapshots[target, release] = {
                lib: Library(
                    ldso if lib == 'ld' else SONAMES[lib],
                    symbols(
                        lookup(files, 'linux/' + directory, lib),
                        release,
                        linux_target=target,
                        lib=lib,
                        aliases=compat.libc_aliases(files, pin, target) if lib == 'c' else (),
                    ),
                )
                for lib in libraries
            }
    return snapshots


def rpc_symbols(path):
    # Machrules emits weak_alias (__call, call); server entry points have
    # no paired internal definition. The generated tables carry byte sizes.
    lines = path.read_text().splitlines()
    names = set(lines)
    for line in lines:
        name, *size = line.split()
        if size:
            yield Export(name, kind='D', size=int(size[0]))
        else:
            yield Export(name, weak='__' + name in names)


def hurd_snapshots(files, release):
    snapshots = {}
    for arch, cpu in HURD['ARCHES'].items():
        ldso = HURD_LDSO[arch]
        libs = {
            lib: Library(
                ldso if lib == 'ld' else HURD_SONAMES[lib],
                symbols(lookup(files, 'hurd/' + cpu, lib), release, lib=lib),
            )
            for lib in CORE + ('pthread', 'rt')
        }
        for lib in ('machuser', 'hurduser'):
            libs[lib] = Library(HURD_SONAMES[lib], list(rpc_symbols(HERE / f'{arch}-{lib}.txt')))
        snapshots[f'{arch}-hurd-gnu', release] = libs
    return snapshots


# Early source lists are incomplete. Read each release's x86-64 DSOs instead.
LEGACY = {
    12: ('lib64', '241678cb766384b7fe31fe0ad0ba4394ede629148084e46ec849ae613c52393a',
         'https://vault.centos.org/6.0/os/x86_64/Packages/glibc-2.12-1.7.el6.x86_64.rpm'),
    13: ('lib/x86_64-linux-gnu', '7b460541152714ff27ce5ccc2857e31ec81a51fde73f9d4a7f15ebd6c0fdfefc',
         'https://old-releases.ubuntu.com/ubuntu/pool/main/e/eglibc/libc6_2.13-0ubuntu13_amd64.deb'),
    14: ('lib64', 'c735d3e0f87786c85284040da7f3d5a479f35b2eed40391b0a504878383e969f',
         'https://ftp.gwdg.de/pub/opensuse/discontinued/distribution/12.1/repo/oss/suse/x86_64/'
         'glibc-2.14.1-14.12.5.x86_64.rpm'),
    15: ('lib64', 'c2f1f6dae3e47ed138f4916b45b6f2072bc9fb328b5bc8003b18b604e576aa3d',
         'https://archives.fedoraproject.org/pub/archive/fedora/linux/releases/17/Everything/'
         'x86_64/os/Packages/g/glibc-2.15-37.fc17.x86_64.rpm'),
    16: ('lib64', 'dd8f87fbb1ac054df5860b0b90c2fcd89c42ff59fd1c289033c376258047aae7',
         'https://archives.fedoraproject.org/pub/archive/fedora/linux/releases/18/Everything/'
         'x86_64/os/Packages/g/glibc-2.16-24.fc18.x86_64.rpm'),
}


def legacy_snapshot(mirrors, directory, digest, url):
    from elftools.elf.elffile import ELFFile
    from . import bsd, glibc_references

    def untyped(port, lib, name):
        raise ValueError(f'{port}/{lib}: untyped export {name}')

    target = 'x86_64-linux-gnu'
    base, filename = url.rsplit('/', 1)
    urls = [f"{root.rstrip('/')}/{filename}" for root in mirrors or [base]]
    libs = {}
    with TemporaryDirectory() as tmp:
        glibc_references.unpack(urls, digest, tmp)
        for lib, soname in {**SONAMES, 'ld': LINUX[target][1]}.items():
            path = (Path(tmp) / directory / soname).resolve(strict=True)
            if not path.is_relative_to(Path(tmp).resolve()):
                raise ValueError(f'{soname} resolves outside the package')
            with path.open('rb') as stream:
                exports = bsd.exports(ELFFile(stream), target, lib, untyped, versioned=True)
                public = [e for e in exports if e.name != e.version
                          and re.fullmatch(r'GLIBC_\d+\.\d+(?:\.\d+)?', e.version or '')]
                libs[lib] = Library(soname, public)
    return libs


def generate(mirrors):
    linux = {('x86_64-linux-gnu', (2, minor, 0)): legacy_snapshot(mirrors, *package)
             for minor, package in LEGACY.items()}
    hurd = {}
    seen = set()
    hurd_url, hurd_digest = HURD['SOURCES']['glibc']
    for filename, digest in pins('glibc').items():
        match = re.fullmatch(r'glibc-2\.(\d+)\.tar\.xz', filename)
        if not match:
            raise ValueError(f'invalid glibc source: {filename}')
        minor = int(match[1])
        if minor in seen:
            raise ValueError(f'duplicate glibc release: {filename}')
        seen.add(minor)
        files = lists(fetch(mirrors or MIRRORS, filename, digest), minor)
        linux.update(linux_snapshots(files, minor))
        if hurd_url.endswith('/' + filename) and digest == hurd_digest:
            hurd = hurd_snapshots(files, (2, minor, 0))
    if not hurd:
        raise ValueError('missing glibc release pinned by build-hurd-pack.py')
    return {'linux-gnu': linux, 'hurd-gnu': hurd}
