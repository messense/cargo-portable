#!/usr/bin/env python3
"""Regenerate Haiku's link-only symbol tables from the header pack source pin."""

from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
PACK = runpy.run_path(str(HERE / "build-header-pack.py"))
DATA = HERE.parent / "crates/cross-sysroot/data"

# Public C entry points in src/system/libnetwork and src/libs/{bsd,gnu}.
# Unlike libroot these libraries have no bootstrap stubs. Keep an allowlist
# rather than exporting static helpers and private resolver internals.
APIS = {
    "network": """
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
    """,
    "bsd": """
        arc4random arc4random_buf arc4random_uniform cfsetspeed close_range closefrom
        daemon dl_iterate_phdr err errc errx explicit_bzero fgetln forkpty
        fts_children fts_close fts_open fts_read fts_set getloadavg getpass
        getprogname getusershell endusershell setusershell issetugid kevent kqueue
        login_tty lutimes openpty pthread_sigqueue readpassphrase reallocf setprogname
        sigblock sigsetmask sl_add sl_find sl_free sl_init strsep strtonum
        strunvis strunvisx strvis strvisx unvis verr verrc verrx vis vwarn vwarnc
        vwarnx warn warnc warnx
    """,
    "gnu": """
        crypt_rn fgetxattr flistxattr fsetxattr getxattr lgetxattr listxattr
        llistxattr lsetxattr pthread_getaffinity_np pthread_setaffinity_np
        sched_getaffinity sched_getcpu sched_setaffinity setxattr
    """,
}


def versions(source, library):
    for name, version in re.findall(r'DEFINE_LIB\w+_SYMBOL_VERSION\("\w+", "(\w+)@@", "(\w+)"\);', source):
        yield f"{name}@@LIB{library.upper()}_{version}"


def main():
    rev = PACK["HAIKU_REV"]
    with PACK["haiku_source"]() as src:
        def read(path):
            return src.extractfile(f"haiku-{rev}/{path}").read().decode()

        root = "src/system/libroot/stubbed/libroot_stubs"
        source = read(root + ".c")
        symbols = list(versions(source, "root"))
        for line in source.splitlines():
            if not line or line.startswith(("#include", "DEFINE_LIBROOT_KERNEL_SYMBOL_VERSION")):
                continue
            if match := re.fullmatch(r"void (\w+)\(\) \{\}", line):
                symbols.append(match[1])
            elif match := re.fullmatch(r"int (\w+);", line):
                # Haiku's bootstrap library uses int placeholders. PIC code
                # accesses these via GOT, never through copy relocations.
                symbols.append(match[1] + " 4")
            else:
                raise ValueError(line)
        if read(root + "_x86.c").strip() != "void ___tls_get_addr() {}":
            raise ValueError("review the i686-only libroot exports")
        symbols.append("i686:___tls_get_addr")
        lines = [f"# Haiku {rev}, scripts/update-haiku-stubs.py", "[root]", *sorted(symbols)]
        for library, names in APIS.items():
            exports = names.split()
            if library == "bsd":
                exports.extend(versions(read("src/libs/bsd/wait.c"), library))
            if library == "network":
                exports.extend(["in6addr_any 16", "in6addr_loopback 16"])
            lines.extend([f"[{library}]", *sorted(exports)])
        (DATA / "haiku.symbols").write_text("\n".join(lines) + "\n", encoding="utf-8")
        (DATA / "haiku.LICENSE").write_text(
            f"Haiku R1/beta6 symbol data and startup conventions\nhttps://github.com/haiku/haiku/tree/{rev}\n"
            "Copyright 2003-2007, Axel Dörfler. Copyright 2009, Ingo Weinhold.\n"
            "Copyright 2019, Haiku, Inc. Copyright 2001, Travis Geiselbrecht.\n\n"
            + read("License.md") + "\n" + read("data/system/data/licenses/NewOS"), encoding="utf-8")


if __name__ == "__main__":
    main()
