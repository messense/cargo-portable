"""Explanations for measured binding differences, never an exclusion list."""

from dataclasses import replace

from .codec import Export


def _known_bindings():
    # Key by the real DSO's GNU build ID, not a directory name or GLIBC
    # symbol version. Other builds of the same release can differ.
    known = {}

    # CentOS glibc-2.17-317.el7.src.rpm: 17 backports per libc. The
    # version of each symbol is bounded below by the port's ABI baseline.
    for build, baseline in (
        ('f3d60ba41bf5e8eaef1a9f2cbfe0ce9be0c33516', (2, 17)),    # aarch64
        ('bfa302e2f16142dfc15c2c8ca263f846520f2c73', (2, 4)),     # armv7hl
        ('205bb298248df53a6600e8213269f984f221370f', (2, 0)),     # i686
        ('9f0508352014d323463733771459a7dee1770cc1', (2, 17)),    # ppc64le
        ('f9fafde281e0e0e2af45911ad0fa115b64c2cea8', (2, 2, 5)),  # x86_64
    ):
        for minor, patch, names in (
            (0, 'rh677316', 'inet_addr inet_makeaddr inet_pton'),
            (1, 'rh677316', 'fgets_unlocked if_freenameindex if_indextoname if_nameindex if_nametoindex'),
            (1, 'rh677316', 'in6addr_any in6addr_loopback'),
            (8, 'rh677316', 'qsort_r'),
            (10, 'rh1065574', 'malloc_info'),
            (17, 'rh1228114', 'clock_getcpuclockid clock_getres clock_gettime clock_nanosleep clock_settime'),
        ):
            version = 'GLIBC_' + '.'.join(map(str, max(baseline, (2, minor))))
            for name in names.split():
                data = name.startswith('in6addr_')
                export = Export(name, version, 'D' if data else 'F', 16 if data else 0, default=True)
                known[build, export] = f'CentOS 7 backport {patch}'

    # rh1163509 replaces the i686 and x86-64 libpthread assembly overrides.
    for build, version in (
        ('bc21c03f20b151a923a3689400386ba342322857', 'GLIBC_2.0'),
        ('2b482b3bae79def4e5bc9791bc6bbdae0e93e359', 'GLIBC_2.2.5'),
    ):
        known[build, Export('pthread_once', version, default=True)] = 'CentOS 7 backport rh1163509'

    # Debian armhf libc6 2.31-13+deb11u11 and libc6-armhf-cross 2.41-11cross1.
    # sysdeps/arm/preconfigure selects assembly by CPU, not float ABI.
    arm31 = 'ba681dc222d01269c96736ba8bb79ac5bd421a32'
    arm41 = 'bffc073a9e076da2ab76e687bf4762e7f8e26835'
    for build in (arm31, arm41):
        known[build, Export('stpcpy', 'GLIBC_2.4', default=True)] = 'ARMv7: armv6/strcpy.S'
    known[arm31, Export('ffs', 'GLIBC_2.4', default=True)] = 'ARMv7: armv6t2/ffs.S'
    return known


KNOWN_BINDINGS = _known_bindings()


def binding_note(build_id, stub, runtime):
    if runtime == replace(stub, weak=True):
        return KNOWN_BINDINGS.get((build_id, stub))
