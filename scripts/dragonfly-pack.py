"""Source-only DragonFly 6.4.2 headers, startup sources and ELF stub inputs."""

from pathlib import Path
import re
import subprocess
import tempfile


COMMIT = "54d7118100cb99b741fe92cfd8d542c623b6f8d0"
REPO = "https://github.com/DragonFlyBSD/DragonFlyBSD"
KERNEL = "sys net netinet netinet6 vm netproto/802_11 bus/cam"
LIBS = "csu libc libm libutil libkvm libexecinfo librt libthread_xu"


def symbols(paths, private=()):
    # The maps describe visibility, not ELF types. Do not expose the private
    # implementation namespace except for the hooks needed by crt1 and headers.
    result = {}
    for path in paths:
        text = re.sub(r"/\*.*?\*/", "", path.read_text(), flags=re.S)
        for version, body in re.findall(r"(DF[\w.]+)\s*\{([^}]*)\}", text):
            for name in re.findall(r"^\s*(\w+)\s*;", body, re.M):
                if version.startswith("DFprivate") and name not in private:
                    continue
                if name in result and result[name] != version:
                    raise ValueError(f"ambiguous DragonFly symbol {name}")
                result[name] = version
    return result


# Data declarations from the public headers and libc/{gen,secure,stdio}.
OBJECTS = {
    4: "errno h_errno signgam daylight opterr optind optopt optreset sys_nerr sys_nsig __mb_cur_max __mb_sb_limit __isthreaded __nan",
    8: "__stdinp __stdoutp __stderrp optarg suboptarg timezone __infinity _CurrentRuneLocale _ThreadRuneLocale __cleanup",
    16: "tzname",
    32: "__fe_dfl_env",
    64: "__stack_chk_guard",
    512: "sys_siglist sys_signame",
    768: "sys_errlist",
    4224: "_DefaultRuneLocale",
}


def stub(part, lib, exports):
    sizes = {name: size for size, names in OBJECTS.items() for name in names.split()}
    asm = []
    if lib == "c":
        # References cause the linker to export the executable's definitions.
        asm.append(".data\n.quad environ, __progname")
    for name in sorted(exports):
        if name in sizes:
            size = sizes[name]
            tls = name in ("errno", "_ThreadRuneLocale")
            section = '.section .tdata,"awT",%progbits' if tls else ".data"
            kind = "tls_object" if tls else "object"
            asm.append(f"{section}\n.balign 8\n.size {name}, {size}")
        else:
            size, kind = 1, "function"
            asm.append(".text")
        asm.append(f".globl {name}\n.type {name}, %{kind}\n{name}: .zero {size}")
    part[f"dragonfly/{lib}.s"] = ("\n".join(asm) + "\n").encode()
    if isinstance(exports, dict):
        lines = []
        for version in sorted(set(exports.values())):
            names = sorted(n for n, v in exports.items() if v == version)
            lines.append(f"{version} {{ global: {'; '.join(names)}; }};")
        part[f"dragonfly/{lib}.map"] = ("\n".join(lines) + "\n").encode()


def add_stubs(root, part):
    # math.h's classification macros call private libc functions such as __isnan.
    private = {"_init_tls", "_rtld_call_init", "__flt_rounds"}
    private.update(re.findall(r"\b__\w+", part["include/dragonfly/math.h"].decode()))
    libc = symbols((root / "lib/libc").glob("*/Symbol.map"), private)
    math = symbols((root / "lib/libm").glob("Symbol.map*"))
    # libpthread.so.0 resolves to thread/libthread_xu.so. Its pthread.map is
    # disabled. Use the implementation's strong aliases, not libc's weak stubs.
    threads = set()
    for path in (root / "lib/libthread_xu/thread").glob("*.c"):
        threads.update(re.findall(r"__strong_reference\(\w+,\s*((?:pthread_|sem_)\w+)\)",
                                   path.read_text(encoding="latin1")))
    for name in threads:
        libc.pop(name, None)
    if libc.get("errno") != "DF404.0" or libc.get("_init_tls") != "DFprivate_1.0" \
            or not {"pthread_create", "pthread_join"} <= threads or "sin" not in math \
            or "__isnan" not in libc or "_ThreadRuneLocale" not in libc:
        raise ValueError("incomplete DragonFly source maps")
    stub(part, "c", libc)
    stub(part, "m", math)
    stub(part, "pthread", threads)
    # These libraries have no version script. Read the public entry points
    # from their installed declarations, excluding macros and callbacks.
    for lib, headers in [
        ("execinfo", ["lib/libexecinfo/execinfo.h"]),
        ("kvm", ["lib/libkvm/kvm.h"]),
        ("util", ["lib/libutil/libutil.h", "lib/libutil/login_cap.h"]),
        ("rt", ["sys/sys/aio.h", "include/mqueue.h"]),
    ]:
        names = set()
        for header in headers:
            text = re.sub(r"/\*.*?\*/", "", (root / header).read_text(), flags=re.S)
            names.update(re.findall(r"^(?:\w+[ \t*]+)+(?:\n[ \t]+)?(?:\(\*)?([a-z]\w*)\s*\(", text, re.M))
        sources = (root / "lib" / f"lib{lib}").glob("*.c")
        implementation = "\n".join(p.read_text(encoding="latin1") for p in sources)
        definitions = set(re.findall(r"^(\w+)\s*\(", implementation, re.M))
        definitions.update(re.findall(r"__weak_reference\(\w+,\s*(\w+)\)", implementation))
        names.intersection_update(definitions)
        if not names:
            raise ValueError(f"missing {lib} declarations")
        stub(part, lib, names)


def generate(root, version):
    if subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip() != COMMIT:
        raise ValueError(f"expected DragonFly {COMMIT}")
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=root):
        raise ValueError("use an unmodified DragonFly checkout")
    part = {"licenses/dragonfly.txt": (root / "COPYRIGHT").read_bytes()}
    part["parts/dragonfly"] = f"""{version}
DragonFly BSD 6.4.2 x86_64, {REPO}/tree/{COMMIT}
include/dragonfly: public headers; dragonfly: lib/csu sources and stub
assembly derived from lib/libc, lib/libm and library declarations.
See licenses/dragonfly.txt and the notices retained in the individual files.
""".encode()
    # Mirror include/Makefile's copies, including the platform overlay on cpu.
    inc = "include/dragonfly/"

    def copy_headers(src, dest):
        if not (root / src).is_dir():
            raise ValueError(f"missing DragonFly source directory {src}")
        for path in (root / src).glob("*.h"):
            part[inc + dest + path.name] = path.read_bytes()

    for sub in ["", "arpa/", "protocols/", "rpc/", "rpcsvc/", "xlocale/"]:
        copy_headers("include/" + sub, sub)
    for d in KERNEL.split():
        copy_headers("sys/" + d, d + "/")
    for d in ["cpu", "machine"]:
        copy_headers("sys/cpu/x86_64/include", d + "/")
    copy_headers("sys/platform/pc64/include", "machine/")
    copy_headers("contrib/openbsd_libm/include/global", "")
    copy_headers("contrib/openbsd_libm/include/amd64", "machine/")
    for h in "aio errno fcntl linker_set poll sched syslog ucontext".split():
        part[inc + h + ".h"] = part[inc + "sys/" + h + ".h"]
    for h in ["libc/tre-regex/regex.h", "libutil/libutil.h", "libutil/login_cap.h",
              "libexecinfo/execinfo.h", "libkvm/kvm.h"]:
        part[inc + Path(h).name] = (root / "lib" / h).read_bytes()
    part[inc + "util.h"] = part[inc + "libutil.h"]
    part[inc + "floatingpoint.h"] = part[inc + "ieeefp.h"]
    for src in ["csu/x86_64/crt1.c", "csu/x86_64/crti.S", "csu/x86_64/crtn.S",
                "csu/common/notes.h", "csu/common/initfini.c", "csu/common/crtbrand.c",
                "libc/include/libc_private.h"]:
        part["dragonfly/" + Path(src).name] = (root / "lib" / src).read_bytes()
    add_stubs(root, part)
    return part


def dragonfly_part(version, source=None):
    if source:
        return generate(Path(source), version)
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["git", "clone", "--depth=1", "--filter=blob:none", "--sparse",
                        "-b", "v6.4.2", REPO + ".git", tmp], check=True)
        subprocess.run(["git", "sparse-checkout", "set", "include", "sys/cpu/x86_64/include",
                        "sys/platform/pc64/include", "contrib/openbsd_libm/include",
                        *("sys/" + d for d in KERNEL.split()), *("lib/" + d for d in LIBS.split())],
                       cwd=tmp, check=True)
        return generate(Path(tmp), version)
