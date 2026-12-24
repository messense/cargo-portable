"""Generate haiku.cabi and haiku.LICENSE from the header pack source pin."""

from functools import cache
import io
import re
import runpy
import tarfile

from . import DATA, SCRIPTS, fetch
from .codec import Export, Library
from sources import fetch_any

PACK = runpy.run_path(str(SCRIPTS / 'build-header-pack.py'))
RELEASE = (0, 0, 0)

# Public C entry points in src/system/libnetwork and src/libs/{bsd,gnu}.
# Unlike libroot these libraries have no bootstrap stubs. Keep an allowlist
# rather than exporting static helpers and private resolver internals.
APIS = {
    'network': '''
        accept accept4 bind connect freeifaddrs getifaddrs getpeername getsockname
        getsockopt if_freenameindex if_indextoname if_nameindex if_nametoindex
        listen recv recvfrom recvmsg send sendmsg sendto setsockopt shutdown
        sockatmark socket socketpair _h_errnop
        inet_addr inet_aton inet_lnaof inet_makeaddr inet_netof inet_network
        inet_ntoa inet_ntop inet_pton getaddrinfo freeaddrinfo getnameinfo gai_strerror
        sethostent endhostent gethostent gethostbyname gethostbyname2 gethostbyaddr
        setnetent endnetent getnetent getnetbyname getnetbyaddr
        setprotoent endprotoent getprotoent getprotobyname getprotobynumber
        setservent endservent getservent getservbyname getservbyport herror hstrerror
    ''',
    'bsd': '''
        arc4random arc4random_buf arc4random_uniform cfsetspeed close_range closefrom
        daemon dl_iterate_phdr err errc errx explicit_bzero fgetln forkpty
        fts_children fts_close fts_open fts_read fts_set getloadavg getpass
        getprogname getusershell endusershell setusershell issetugid kevent kqueue
        login_tty lutimes openpty pthread_sigqueue readpassphrase reallocf setprogname
        sigblock sigsetmask sl_add sl_find sl_free sl_init strsep strtonum
        strunvis strunvisx strvis strvisx unvis verr verrc verrx vis vwarn vwarnc
        vwarnx warn warnc warnx
    ''',
    'gnu': '''
        crypt_rn fgetxattr flistxattr fsetxattr getxattr lgetxattr listxattr
        llistxattr lsetxattr pthread_getaffinity_np pthread_setaffinity_np
        sched_getaffinity sched_getcpu sched_setaffinity setxattr
    ''',
}


def _versions(source: str, library: str):
    prefix = f'LIB{library.upper()}_'
    for name, version in re.findall(r'DEFINE_LIB\w+_SYMBOL_VERSION\("\w+", "(\w+)@@", "(\w+)"\);', source):
        yield Export(name, prefix + version, default=True)


def _archive_bytes(mirrors) -> bytes:
    rev = PACK['HAIKU_REV']
    url = PACK['HAIKU_URL']
    sha = PACK['HAIKU_SHA256']
    if mirrors:
        return fetch(mirrors, f'haiku-{rev}.tar.gz', sha)
    return fetch_any([url], sha)


@cache
def _build(mirrors: tuple[str, ...]):
    rev = PACK['HAIKU_REV']
    raw = _archive_bytes(mirrors)
    with tarfile.open(fileobj=io.BytesIO(raw), mode='r:gz') as src:
        def read(path: str) -> str:
            return src.extractfile(f'haiku-{rev}/{path}').read().decode()

        root = 'src/system/libroot/stubbed/libroot_stubs'
        source = read(root + '.c')
        root_exports = list(_versions(source, 'root'))
        for line in source.splitlines():
            if not line or line.startswith(('#include', 'DEFINE_LIBROOT_KERNEL_SYMBOL_VERSION')):
                continue
            if match := re.fullmatch(r'void (\w+)\(\) \{\}', line):
                root_exports.append(Export(match[1]))
            elif match := re.fullmatch(r'int (\w+);', line):
                # Haiku's bootstrap library uses int placeholders. PIC code
                # accesses these via GOT, never through copy relocations.
                root_exports.append(Export(match[1], kind='D', size=4))
            else:
                raise ValueError(line)
        if read(root + '_x86.c').strip() != 'void ___tls_get_addr() {}':
            raise ValueError('review the i686-only libroot exports')

        shared = {}
        for library, names in APIS.items():
            exports = [Export(name) for name in names.split()]
            if library == 'bsd':
                exports.extend(_versions(read('src/libs/bsd/wait.c'), library))
            if library == 'network':
                exports.extend([
                    Export('in6addr_any', kind='D', size=16),
                    Export('in6addr_loopback', kind='D', size=16),
                ])
            shared[library] = Library(f'lib{library}.so', exports)

        notice = (
            f'Haiku R1/beta6 symbol data and startup conventions\n'
            f'https://github.com/haiku/haiku/tree/{rev}\n'
            'Copyright 2003-2007, Axel Dörfler. Copyright 2009, Ingo Weinhold.\n'
            'Copyright 2019, Haiku, Inc. Copyright 2001, Travis Geiselbrecht.\n\n'
            + read('License.md')
            + '\n'
            + read('data/system/data/licenses/NewOS')
        ).encode('utf-8')

    cells = {
        ('i686', RELEASE): {
            'root': Library('libroot.so', [*root_exports, Export('___tls_get_addr')]),
            **shared,
        },
        ('x86_64', RELEASE): {
            'root': Library('libroot.so', root_exports),
            **shared,
        },
    }
    return {'haiku': cells}, {DATA / 'haiku.LICENSE': notice}


def generate(mirrors):
    return _build(tuple(mirrors or ()))[0]


def extra_files(mirrors):
    return _build(tuple(mirrors or ()))[1]
