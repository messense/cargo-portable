"""Generate linux-gnu.cabi and hurd-gnu.cabi from pinned GNU libc releases.

Refresh the Hurd MiG inputs with build-hurd-pack.py --update-abi first when
changing their source pins. Neither generator needs a target libc build.
"""

from functools import cache
import io
import re
import runpy
import tarfile

from . import HERE, SCRIPTS, bindings, compat, fetch, pins
from .codec import Export

HURD = runpy.run_path(str(SCRIPTS / 'build-hurd-pack.py'))
MIRRORS = ['https://mirrors.kernel.org/gnu/glibc', 'https://ftp.gnu.org/gnu/glibc']

# Each entry is an ABI, not a Rust triple. Aliases with stricter Rust floors
# (e.g. MIPS R6 and Vega) are still checked by GnuArch::floor.
LINUX = {
    'x86_64-linux-gnu': 'x86_64/64',
    'x86_64-linux-gnux32': 'x86_64/x32',
    'x86-linux-gnu': 'i386',
    'aarch64-linux-gnu': 'aarch64',
    'aarch64_be-linux-gnu': 'aarch64',
    'arm-linux-gnueabi': 'arm/le',
    'arm-linux-gnueabihf': 'arm/le',
    'armeb-linux-gnueabi': 'arm/be',
    'mips-linux-gnueabihf': 'mips/mips32/fpu',
    'mipsel-linux-gnueabihf': 'mips/mips32/fpu',
    'mips64-linux-gnuabi64': 'mips/mips64/n64',
    'mips64el-linux-gnuabi64': 'mips/mips64/n64',
    'powerpc-linux-gnueabihf': 'powerpc/powerpc32/fpu',
    'powerpc64-linux-gnu': 'powerpc/powerpc64/be',
    'powerpc64le-linux-gnu': 'powerpc/powerpc64/le',
    'sparc-linux-gnu': 'sparc/sparc32',
    'sparc64-linux-gnu': 'sparc/sparc64',
    's390x-linux-gnu': 's390/s390-64',
    'riscv64-linux-gnu': 'riscv/rv64',
    'riscv32-linux-gnu': 'riscv/rv32',
    'loongarch64-linux-gnu': 'loongarch/lp64',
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
    result = []
    for name, label, kind, size, version in records:
        default = version == defaults.get(name)
        weak = linux_target is not None and bindings.weak(
            linux_target, release[1], lib, name, kind, default)
        result.append(export(name, label, kind, size, weak=weak, default=default))
    return result


def linux_snapshots(files, minor):
    libraries = CORE + (('pthread', 'dl', 'rt', 'util') if minor < 34 else ())
    snapshots = {}
    for target, directory in LINUX.items():
        if minor < FLOORS.get(target, 17):
            continue
        # The first ELFv2 lists shipped in 2.19 with a 2.17 baseline.
        if target == 'powerpc64le-linux-gnu' and minor < 19:
            continue
        first = 17 if target == 'powerpc64le-linux-gnu' and minor == 19 else minor
        for pin in range(first, minor + 1):
            release = (2, pin, 0)
            snapshots[target, release] = {
                lib: symbols(lookup(files, 'linux/' + directory, lib), release,
                             linux_target=target, lib=lib,
                             aliases=compat.libc_aliases(files, pin, target) if lib == 'c' else ())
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
        libs = {lib: symbols(lookup(files, 'hurd/' + cpu, lib), release)
                for lib in CORE + ('pthread', 'rt')}
        for lib in ('machuser', 'hurduser'):
            libs[lib] = list(rpc_symbols(HERE / f'{arch}-{lib}.txt'))
        snapshots[f'{arch}-hurd-gnu', release] = libs
    return snapshots


def generate(mirrors):
    linux, hurd = {}, {}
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
