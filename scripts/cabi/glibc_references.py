"""CI inputs for comparing generated Linux stubs with real glibc releases."""

from dataclasses import replace
import hashlib
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from . import HERE, fetch_any
from .codec import Export
from .glibc_comparison import KNOWN_BINDINGS


def expected_differences():
    # Compare both exports, including absence, rather than accepting a symbol
    # name or a number of differences. Each build ID identifies one real DSO.
    expected = {(build, 'binding', stub, replace(stub, weak=True))
                for build, stub in KNOWN_BINDINGS}

    # CentOS 7 backported the retirement of ten libresolv entry points.
    for build, version in (
        ('b7c5e25b2d981dbf38e8780b745f5fb755399b7b', 'GLIBC_2.17'),  # aarch64
        ('87140cf55d008f3440ce0b7badc09a7ce106a108', 'GLIBC_2.4'),   # armv7hl
        ('b92d5bbfd566dc7c8a9df4ecfb0e6bf356b1b6ce', 'GLIBC_2.0'),   # i686
        ('3d012df5db0ade418e3bfdf03bd0be1b89cfe911', 'GLIBC_2.17'),  # ppc64le
        ('c3b2dd93cd59a17ea97148ec98c2667adb9987a3', 'GLIBC_2.2.5'),  # x86_64
    ):
        for name in ('_gethtbyaddr', '_gethtbyname', '_gethtbyname2', '_gethtent', '_sethtent',
                     'res_gethostbyaddr', 'res_gethostbyname', 'res_gethostbyname2',
                     'res_send_setqhook', 'res_send_setrhook'):
            stub = Export(name, version, default=True)
            expected.add((build, 'compat-only', stub, replace(stub, default=False)))

    # CentOS 7 AArch64 libc adds _mcount; its AArch64 and ARMv7 libpthread
    # builds lack the non-default pthread_atfork in the upstream snapshots.
    expected.add(('f3d60ba41bf5e8eaef1a9f2cbfe0ce9be0c33516', 'runtime-only', None,
                  Export('_mcount', 'GLIBC_2.18', default=True)))
    for build, version in (('3589e1f6842b5c6c4aa29b356fbe7947e4997b27', 'GLIBC_2.17'),
                           ('52dd87811f81caabb86d65a6dd94e738a732f4f8', 'GLIBC_2.4')):
        expected.add((build, 'stub-only', Export('pthread_atfork', version), None))
    return expected


def unpack(urls, digest, root):
    cache = Path('.cache/glibc-runtimes') / digest
    if cache.is_file():
        data = cache.read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f'{cache}: cached package checksum mismatch')
    else:
        data = fetch_any(urls, digest)
        cache.parent.mkdir(parents=True, exist_ok=True)
        cache.write_bytes(data)
    if urls[0].endswith('.rpm'):
        archive = subprocess.check_output(['rpm2cpio'], input=data)
        subprocess.run(['cpio', '-idm', '--quiet'], cwd=root, input=archive, check=True)
    else:
        subprocess.run(['dpkg-deb', '-x', '-', root], input=data, check=True)


def references(binary):
    rows = (HERE / 'glibc-runtimes.sha256').read_text().splitlines()
    # Most rows have no expected differences, so losing one would otherwise pass.
    if len(rows) < 36:
        raise ValueError(f'incomplete glibc reference matrix: only {len(rows)} packages')
    seen = set()
    for line in rows:
        target, lib, loader, digest, url = line.split()
        if target in seen:
            raise ValueError(f'duplicate glibc reference: {target}')
        seen.add(target)
        print(f'{target}: {url}', flush=True)
        stubs = Path(subprocess.check_output(
            [binary, 'portable', 'sysroot', '--target', target], text=True).strip())
        names = {'libc.so.6', 'libm.so.6', 'libresolv.so.2', Path(loader).name}
        if int(target.rsplit('.', 1)[1]) < 34:
            names.update(('libpthread.so.0', 'libdl.so.2', 'librt.so.1', 'libutil.so.1'))
        actual = {p.name for p in stubs.glob('*.so.*')} - {'libgcc_s.so.1'}
        if actual != names:
            raise ValueError(f'{target}: missing {sorted(names - actual)}, extra {sorted(actual - names)}')
        with TemporaryDirectory() as tmp:
            unpack([url], digest, tmp)
            runtime = Path(tmp) / lib
            for name in sorted(names):
                path = runtime / (loader if name == Path(loader).name else name)
                if not path.resolve(strict=True).is_relative_to(Path(tmp).resolve()):
                    raise ValueError(f'{path} resolves outside the pinned package')
                yield stubs / name, path
