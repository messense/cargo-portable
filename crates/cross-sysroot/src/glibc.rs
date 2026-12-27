//! glibc sysroot generator: versioned stub shared libraries from CABI snapshots,
//! plus `Scrt1.o`, `libc_nonshared.a` and a `libgcc_s.so.1` stub.
//! Only Vega needs Clang, for static libunwind.

mod hurd;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::ar;
use crate::cabi::{self, Export, Header, Kind};
use crate::elf::{self, Stubs};
use crate::target::{DefaultLinker, GlibcVersion, GnuArch, Target, arm_or_thumb};
use crate::toolchain::Toolchain;

/// The Linux glibc CABI database, including big-endian PowerPC.
static LINUX: &[u8] = include_bytes!("../data/linux-gnu.cabi");

fn database(target: &Target) -> (&'static [u8], &'static str) {
    if target.is_hurd() {
        (hurd::ABI, "hurd-gnu")
    } else {
        (LINUX, "linux-gnu")
    }
}

pub(crate) fn abi_hash(target: &Target) -> Result<String> {
    target.gnu_arch()?;
    Ok(crate::cache::hash(database(target).0))
}

/// Whether `rust-lld` cannot link `target` and `mold` is required.
pub fn requires_mold(target: &Target) -> bool {
    target.requires_mold()
}

fn versions(header: &Header<'_>) -> Result<Vec<GlibcVersion>> {
    header
        .releases
        .iter()
        .map(|&[major, minor, patch]| {
            Ok(GlibcVersion::new(
                major.try_into()?,
                minor.try_into()?,
                patch.try_into()?,
            ))
        })
        .collect()
}

fn stub_asm(exports: &[Export<'_>], ptr64: bool) -> String {
    // Export Scrt1.o's `_IO_stdin_used` from the executable so glibc does
    // not assume the pre-2.1 `FILE` ABI on targets that still have it.
    let refs: &[&str] = if exports
        .iter()
        .any(|e| e.name == "_IO_stdin_" && matches!(e.kind, Kind::Object(_)))
    {
        &["_IO_stdin_used"]
    } else {
        &[]
    };
    cabi::stub_asm(exports, ptr64, refs)
}

pub(crate) const SANITIZER_GLIBC: GlibcVersion = GlibcVersion::new(2, 34, 0);

pub(crate) fn is_sanitizer(triple: &str) -> bool {
    crate::gnu_arch::X86_64.rust[1..].contains(&triple)
}

/// Symbol versions cannot express which sysconf selectors libc accepts.
pub fn sanitizer_warning(target: &Target) -> Option<String> {
    (target.glibc()? < SANITIZER_GLIBC && is_sanitizer(&target.triple)).then(|| {
        format!("{target}: Rust's prebuilt sanitizer runtime calls sysconf(_SC_SIGSTKSZ) and can abort at startup on glibc older than {SANITIZER_GLIBC}")
    })
}

/// Check the requested glibc against the embedded ABI and Rust's minimum.
pub fn check_version(target: &Target) -> Result<()> {
    selection(target, false).map(|_| ())
}

/// Validate a standalone C/C++ pin, which need not link Rust's standard library.
pub fn check_native_version(target: &Target) -> Result<()> {
    selection(target, true).map(|_| ())
}

/// First recorded default exports for symbols absent from the selected ABI.
/// Only used after a link failure, never to reject an archive before linking.
pub fn newer_exports<'a>(
    target: &Target,
    mut missing: BTreeSet<&'a str>,
) -> Result<BTreeMap<&'a str, GlibcVersion>> {
    let (header, selected) = selection(target, true)?;
    let arch = target.gnu_arch()?.abilists;
    let releases = versions(&header)?;
    let db = header.inflate()?;
    let mut found = BTreeMap::new();
    for version in releases {
        let release = [version.major, version.minor, version.patch].map(u64::from);
        if release < selected || missing.is_empty() {
            continue;
        }
        for lib in db.snapshot(arch, release)?.values() {
            for export in &lib.exports {
                if export.default
                    && let Some(name) = missing.take(export.name)
                    && release > selected
                {
                    found.insert(name, version);
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn selection(target: &Target, standalone: bool) -> Result<(Header<'static>, [u64; 3])> {
    let arch = target.gnu_arch()?;
    let want = target.glibc().context("not a glibc target")?;
    let legacy = standalone && target.triple == "x86_64-unknown-linux-gnu";
    let floor = if legacy {
        GlibcVersion::new(2, 12, 0)
    } else {
        arch.floor(&target.triple)
    };
    if want < floor {
        if legacy {
            bail!(
                "glibc {want} is older than {floor}, the oldest standalone ABI for {}",
                target.triple
            );
        }
        bail!(
            "glibc {want} is older than {}, the oldest the Rust standard library supports on {}",
            floor,
            target.triple
        );
    }
    let (data, family) = database(target);
    let header = Header::parse(data, family)?;
    let release = [want.major, want.minor, want.patch].map(u64::from);
    if !header.releases.contains(&release) {
        let list: Vec<_> = versions(&header)?
            .iter()
            .filter(|&&v| v >= floor)
            .map(ToString::to_string)
            .collect();
        bail!(
            "unknown glibc version {want}; known versions: {}",
            list.join(", ")
        );
    }
    header
        .cell(arch.abilists, release)
        .with_context(|| format!("unsupported glibc {want} for {}", target.triple))?;
    Ok((header, release))
}

/// Build a complete glibc sysroot for `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    build_selected(tc, target, out, selection(target, false)?)
}

pub(crate) fn build_selected(
    tc: &Toolchain,
    target: &Target,
    out: &Path,
    (header, release): (Header<'static>, [u64; 3]),
) -> Result<()> {
    // Instrumenting crtbeginS puts ASan redzones between constructor entries
    // and makes even a clean executable fail before main.
    let triple = target.native_triple();
    if triple != target.triple {
        tc.prepare_std(triple)?;
        let mut native = target.clone();
        native.triple = triple.to_owned();
        return build_selected(tc, &native, out, (header, release));
    }
    let arch = target.gnu_arch()?;
    let want = target.glibc().context("not a glibc target")?;
    elf::check_linker(target)?;
    let db = header.inflate()?;
    let mut libs = db.snapshot(arch.abilists, release)?;
    let hurd = target.is_hurd();

    for req in ["c", "m", "ld", "resolv"] {
        if !libs.contains_key(req) {
            bail!("missing glibc library {req}");
        }
    }
    if hurd {
        for req in ["pthread", "rt", "machuser", "hurduser"] {
            if !libs.contains_key(req) {
                bail!("missing Hurd library {req}");
            }
        }
    }

    let work_dir = out.join("work");
    let work = work_dir.as_path();
    fs::create_dir_all(work)?;
    // i386 Hurd binaries request /lib/ld.so, a symlink to ld.so.1.
    let ldso_name = if arch.ldso == "/lib/ld.so" {
        "ld.so.1"
    } else {
        Path::new(arch.ldso).file_name().unwrap().to_str().unwrap()
    };
    // MIPS R6 shares the MIPS ABI snapshot with a NaN2008 loader soname.
    libs.get_mut("ld").unwrap().soname = ldso_name;
    cabi::check_outputs(&libs, |name, _| name != "ld", &[])?;
    // Everything below is independent; run the compiler and linker jobs in parallel.
    let libc_symbols = libs["c"]
        .exports
        .iter()
        .filter(|e| e.kind == Kind::Function)
        .map(|e| e.name)
        .collect();
    let stubs = Stubs {
        tc,
        target,
        work,
        out,
    };
    for name in ["pthread", "dl", "rt", "util"] {
        if !libs.contains_key(name) {
            // Merged into libc since 2.34, but rustc still passes -lpthread etc.
            ar::write(&out.join(format!("lib{name}.a")), &[], ar::Kind::Gnu)?;
        }
    }
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    for (&name, lib) in &libs {
        let asm = stub_asm(&lib.exports, arch.ptr64);
        let script = cabi::version_script(lib.exports.iter().filter_map(|e| e.version));
        let map = if script.is_empty() {
            None
        } else {
            let file = format!("stub_{name}.map");
            fs::write(work.join(&file), script)?;
            Some(file)
        };
        let soname = lib.soname;
        if name != "c" && name != "ld" {
            // `-l<name>` looks for lib<name>.so.
            fs::write(
                out.join(format!("lib{name}.so")),
                format!("INPUT ( {soname} )\n"),
            )?;
        }
        jobs.push(Box::new(move || {
            stubs.link(&format!("stub_{name}"), &asm, soname, map.as_deref())
        }));
    }
    let libc_soname = libs["c"].soname;
    let group = if hurd {
        format!(
            "{libc_soname} AS_NEEDED ( {} {} )",
            libs["machuser"].soname, libs["hurduser"].soname
        )
    } else {
        libc_soname.to_owned()
    };
    fs::write(
        out.join("libc.so"),
        format!("GROUP ( {group} libc_nonshared.a AS_NEEDED ( {ldso_name} ) )\n"),
    )?;

    if target.triple.contains("-vega-") {
        jobs.push(Box::new(|| {
            crate::unwind::build(tc, target, work, &out.join("libunwind.a"))
        }));
    } else {
        jobs.push(Box::new(|| build_gcc_s(stubs, arch)));
    }
    jobs.push(Box::new(|| build_crt(tc, target, arch, want, work, out)));
    let libc_symbols = &libc_symbols;
    jobs.push(Box::new(move || {
        build_nonshared(tc, target, arch, want, libc_symbols, work, out)
    }));

    elf::run_jobs(jobs)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// `libgcc_s.so.1` stub exporting the GCC unwinder ABI with GCC's symbol
/// versions. The real one is on every glibc system.
fn build_gcc_s(stubs: Stubs<'_>, arch: &GnuArch) -> Result<()> {
    // GCC kept the historical glibc versions of the DWARF registration API
    // on most Linux targets. ARM EHABI has no DWARF frame registry.
    let mut symbols = arch.gcc_s.to_vec();
    if arch.abilists.starts_with("mips")
        || matches!(
            arch.abilists,
            "powerpc64-linux-gnu" | "sparc-linux-gnu" | "sparc64-linux-gnu"
        )
    {
        symbols.push(("__clear_cache", "GCC_3.0"));
    }
    // Long double uses the x87 extended ABI on x86 and TFmode on these
    // other targets. s390x introduced its TFmode helpers one release later.
    match arch.abilists {
        "x86_64-linux-gnu"
        | "x86_64-linux-gnux32"
        | "x86-linux-gnu"
        | "i686-hurd-gnu"
        | "x86_64-hurd-gnu" => symbols.extend([
            ("__mulxc3", "GCC_4.0.0"),
            ("__divxc3", "GCC_4.0.0"),
            ("__powixf2", "GCC_4.0.0"),
        ]),
        // Compiler-rt supplies the IBM double-double complex operations on
        // 32-bit PowerPC, but its generic powitf2 requires native __int128.
        "powerpc-linux-gnueabihf" => symbols.push(("__powitf2", "GCC_4.1.0")),
        "aarch64-linux-gnu"
        | "aarch64_be-linux-gnu"
        | "loongarch64-linux-gnu"
        | "powerpc64-linux-gnu"
        | "powerpc64le-linux-gnu"
        | "sparc-linux-gnu"
        | "sparc64-linux-gnu"
        | "riscv64-linux-gnu"
        | "riscv32-linux-gnu"
        | "s390x-linux-gnu" => {
            let version = match arch.abilists {
                "s390x-linux-gnu" => "GCC_4.1.0",
                // GCC introduced 128-bit long double under a separate ABI on SPARC32.
                "sparc-linux-gnu" => "GCC_LDBL_4.0.0",
                _ => "GCC_4.0.0",
            };
            symbols.extend([
                ("__multc3", version),
                ("__divtc3", version),
                ("__powitf2", version),
            ]);
        }
        _ => {}
    }
    // Clang lowers IBM double-double arithmetic and integer conversions to libgcc calls.
    if matches!(
        arch.abilists,
        "powerpc64-linux-gnu" | "powerpc64le-linux-gnu"
    ) {
        symbols.extend([
            ("__gcc_qadd", "GCC_3.4.4"),
            ("__gcc_qsub", "GCC_3.4.4"),
            ("__gcc_qmul", "GCC_3.4.4"),
            ("__gcc_qdiv", "GCC_3.4.4"),
            ("__floatditf", "GCC_3.0"),
            ("__floatunditf", "GCC_4.2.0"),
            ("__fixtfdi", "GCC_3.0"),
            ("__fixunstfdi", "GCC_3.0"),
            ("__floattitf", "GCC_3.0"),
            ("__floatuntitf", "GCC_4.2.0"),
            ("__fixtfti", "GCC_3.0"),
            ("__fixunstfti", "GCC_3.0"),
        ]);
    }
    let frame_version = match arch.abilists {
        "arm-linux-gnueabi" | "armeb-linux-gnueabi" | "arm-linux-gnueabihf" => None,
        "x86_64-linux-gnu" | "x86_64-hurd-gnu" | "i686-hurd-gnu" => Some("GCC_3.0"),
        "s390x-linux-gnu" | "sparc64-linux-gnu" => Some("GLIBC_2.2"),
        _ => Some("GLIBC_2.0"),
    };
    if let Some(v) = frame_version {
        symbols.extend([
            ("__register_frame", v),
            ("__register_frame_info", v),
            ("__register_frame_info_bases", "GCC_3.0"),
            ("__register_frame_info_table", v),
            ("__register_frame_info_table_bases", "GCC_3.0"),
            ("__register_frame_table", v),
            ("__deregister_frame", v),
            ("__deregister_frame_info", v),
            ("__deregister_frame_info_bases", "GCC_3.0"),
        ]);
    }
    stubs.gcc_stub(&symbols)
}

/// `Scrt1.o` (`_start`, `_IO_stdin_used`, the ABI note and, before 2.34,
/// `__libc_csu_init`), `crtbeginS.o` (a hidden `__dso_handle`, which
/// executables and shared libraries both need) and the rust-lld crt objects.
fn build_crt(
    tc: &Toolchain,
    target: &Target,
    arch: &GnuArch,
    want: GlibcVersion,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let old_init = want < GlibcVersion::new(2, 34, 0);
    let pick = |p: (&'static str, &'static str)| if old_init { p.0 } else { p.1 };
    let start = arch
        .start
        .replace("INIT_LOAD", pick(arch.init_load))
        .replace("INIT_LIT", pick(arch.init_lit));
    let abi_tag = if target.is_hurd() {
        "1, 0, 0, 0"
    } else {
        "0, 3, 2, 0"
    };
    let extra = format!(
        "
.section .rodata.cst4,\"aM\",%progbits,4
.balign 4
.globl _IO_stdin_used
.type _IO_stdin_used, %object
.size _IO_stdin_used, 4
_IO_stdin_used: .long 0x20001
.section .note.ABI-tag,\"a\",%note
.balign 4
.long 4, 16, 1
.asciz \"GNU\"
.long {abi_tag}
.section .note.GNU-stack,\"\",%progbits
"
    );
    let mut src = format!(
        "#![no_std]\ncore::arch::global_asm!({:?}, options(raw));\n",
        format!("{start}{extra}")
    );
    if old_init {
        // __libc_start_main before 2.34 expects the executable to run its own
        // init arrays through this callback (glibc's csu/elf-init.c).
        src.push_str(
            r#"
type F = unsafe extern "C" fn(i32, *const *const u8, *const *const u8);
unsafe extern "C" {
    static __preinit_array_start: F; static __preinit_array_end: F;
    static __init_array_start: F; static __init_array_end: F;
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __libc_csu_init(c: i32, v: *const *const u8, e: *const *const u8) {
    unsafe {
        let mut p = &raw const __preinit_array_start;
        while p < &raw const __preinit_array_end { (*p)(c, v, e); p = p.add(1); }
        let mut p = &raw const __init_array_start;
        while p < &raw const __init_array_end { (*p)(c, v, e); p = p.add(1); }
    }
}
"#,
        );
    }
    let obj = tc.compile_obj(&target.triple, &src, work, "Scrt1")?;
    fs::copy(obj, out.join("Scrt1.o"))?;

    elf::crtbegin(tc, target, work, out, arch.ptr64)?;
    if target.default_linker() == DefaultLinker::RustLld {
        lld_crt(tc, target, work, out, arch.ptr64)?;
    }
    Ok(())
}

/// `lld/crtbeginS.o` and `lld/crtendS.o`, for rust-lld links. GCCs built
/// without `--enable-initfini-array` register constructors in `.ctors` and
/// destructors in `.dtors`, rustup's s390x profiler and sanitizer runtimes
/// among them. GNU ld, mold and wild move those into `.init_array` and
/// `.fini_array`; rust-lld leaves them to crtbegin and crtend, as GCC's
/// crtstuff.c has them. This `crtbeginS.o` adds the `-1` heads of both
/// tables and runs them, and `crtendS.o` ends them with a zero. lld sorts
/// the two files' sections first and last by their names.
fn lld_crt(tc: &Toolchain, target: &Target, work: &Path, out: &Path, ptr64: bool) -> Result<()> {
    let dir = out.join("lld");
    fs::create_dir_all(&dir)?;
    let src = format!(
        r#"#![no_std]
core::arch::global_asm!({:?}, options(raw));
// Each DSO must use its own callbacks and tables even under RTLD_GLOBAL.
core::arch::global_asm!(
    ".hidden {{0}}, {{1}}, {{2}}, {{3}}, {{4}}, {{5}}",
    sym ctors, sym dtors, sym CTOR_LIST, sym DTOR_LIST, sym INIT, sym FINI,
);
type F = unsafe extern "C" fn();
const WORD: usize = core::mem::size_of::<F>();
unsafe extern "C" {{
    static __CTOR_END__: usize;
    static __DTOR_END__: usize;
}}
#[used]
#[unsafe(link_section = ".ctors")]
static mut CTOR_LIST: usize = usize::MAX;
#[used]
#[unsafe(link_section = ".dtors")]
static mut DTOR_LIST: usize = usize::MAX;
// The linker joins separate input sections, not an array in either sentinel's
// allocation. Read each slot by address and skip zero-filled alignment gaps.
unsafe fn call(addr: usize) {{
    if let Some(f) = core::ptr::read_volatile(addr as *const Option<F>) {{
        f();
    }}
}}
// Constructors run from the last to the first, destructors the other way.
extern "C" fn ctors() {{
    unsafe {{
        let start = &raw const CTOR_LIST as usize + WORD;
        let mut p = &raw const __CTOR_END__ as usize;
        while p > start {{
            p -= WORD;
            call(p);
        }}
    }}
}}
extern "C" fn dtors() {{
    unsafe {{
        let mut p = &raw const DTOR_LIST as usize + WORD;
        let end = &raw const __DTOR_END__ as usize;
        while p < end {{
            call(p);
            p += WORD;
        }}
    }}
}}
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = ctors;
#[used]
#[unsafe(link_section = ".fini_array")]
static FINI: extern "C" fn() = dtors;
"#,
        elf::dso_handle(ptr64)
    );
    let obj = tc.compile_obj(&target.triple, &src, work, "lld_crtbeginS")?;
    fs::copy(obj, dir.join("crtbeginS.o"))?;
    let word = if ptr64 { ".quad" } else { ".long" };
    let size = if ptr64 { 8 } else { 4 };
    let end = format!(
        ".section .ctors,\"aw\",%progbits\n.balign {size}\n.globl __CTOR_END__\n.hidden __CTOR_END__\n__CTOR_END__: {word} 0\n\
         .section .dtors,\"aw\",%progbits\n.balign {size}\n.globl __DTOR_END__\n.hidden __DTOR_END__\n__DTOR_END__: {word} 0\n\
         .section .note.GNU-stack,\"\",%progbits\n"
    );
    let obj = tc.assemble(&target.triple, &end, work, "lld_crtendS")?;
    fs::copy(obj, dir.join("crtendS.o"))?;
    Ok(())
}

/// `libc_nonshared.a`: the statically linked part of glibc, one archive member
/// per function so the linker only pulls in what is used. All of it is
/// hidden, like in glibc, so each shared object gets its own copy.
fn build_nonshared(
    tc: &Toolchain,
    target: &Target,
    arch: &GnuArch,
    want: GlibcVersion,
    libc: &BTreeSet<&str>,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let (sv, mv) = (arch.stat_ver, arch.mknod_ver);
    // (symbol, required libc function, Rust signature and body)
    let mut funcs: Vec<(&str, &str, String)> = vec![
        ("atexit", "__cxa_atexit", "atexit(f: extern \"C\" fn()) -> i32 { unsafe { __cxa_atexit(f, core::ptr::null_mut(), &raw const __dso_handle) } }".into()),
        ("at_quick_exit", "__cxa_at_quick_exit", "at_quick_exit(f: extern \"C\" fn()) -> i32 { unsafe { __cxa_at_quick_exit(f, &raw const __dso_handle) } }".into()),
        ("pthread_atfork", "__register_atfork", "pthread_atfork(p: Option<extern \"C\" fn()>, a: Option<extern \"C\" fn()>, c: Option<extern \"C\" fn()>) -> i32 { unsafe { __register_atfork(p, a, c, &raw const __dso_handle) } }".into()),
        ("__stack_chk_fail_local", "__stack_chk_fail", "__stack_chk_fail_local() -> ! { unsafe { __stack_chk_fail() } }".into()),
    ];
    // Until 2.33, stat and friends were static wrappers around versioned
    // __xstat-style functions.
    if want <= GlibcVersion::new(2, 32, 0) {
        for (n, call, params, args) in [
            ("stat", "__xstat", "p: *const u8, b: *mut V", "p, b"),
            ("lstat", "__lxstat", "p: *const u8, b: *mut V", "p, b"),
            ("fstat", "__fxstat", "f: i32, b: *mut V", "f, b"),
            (
                "fstatat",
                "__fxstatat",
                "d: i32, p: *const u8, b: *mut V, fl: i32",
                "d, p, b, fl",
            ),
            ("stat64", "__xstat64", "p: *const u8, b: *mut V", "p, b"),
            ("lstat64", "__lxstat64", "p: *const u8, b: *mut V", "p, b"),
            ("fstat64", "__fxstat64", "f: i32, b: *mut V", "f, b"),
            (
                "fstatat64",
                "__fxstatat64",
                "d: i32, p: *const u8, b: *mut V, fl: i32",
                "d, p, b, fl",
            ),
        ] {
            funcs.push((
                n,
                call,
                format!("{n}({params}) -> i32 {{ unsafe {{ {call}({sv}, {args}) }} }}"),
            ));
        }
        funcs.push(("mknod", "__xmknod", format!("mknod(p: *const u8, m: u32, d: u64) -> i32 {{ let mut d = d; unsafe {{ __xmknod({mv}, p, m, &mut d) }} }}")));
        funcs.push(("mknodat", "__xmknodat", format!("mknodat(f: i32, p: *const u8, m: u32, d: u64) -> i32 {{ let mut d = d; unsafe {{ __xmknodat({mv}, f, p, m, &mut d) }} }}")));
    }
    let decls = r#"#![no_std]
#![allow(improper_ctypes, clashing_extern_declarations)]
use core::ffi::c_void as V;
unsafe extern "C" {
    static __dso_handle: u8;
    fn __cxa_atexit(f: extern "C" fn(), a: *mut V, d: *const u8) -> i32;
    fn __cxa_at_quick_exit(f: extern "C" fn(), d: *const u8) -> i32;
    fn __register_atfork(p: Option<extern "C" fn()>, a: Option<extern "C" fn()>, c: Option<extern "C" fn()>, d: *const u8) -> i32;
    fn __stack_chk_fail() -> !;
    fn __xstat(v: i32, p: *const u8, b: *mut V) -> i32; fn __lxstat(v: i32, p: *const u8, b: *mut V) -> i32;
    fn __fxstat(v: i32, f: i32, b: *mut V) -> i32; fn __fxstatat(v: i32, d: i32, p: *const u8, b: *mut V, fl: i32) -> i32;
    fn __xstat64(v: i32, p: *const u8, b: *mut V) -> i32; fn __lxstat64(v: i32, p: *const u8, b: *mut V) -> i32;
    fn __fxstat64(v: i32, f: i32, b: *mut V) -> i32; fn __fxstatat64(v: i32, d: i32, p: *const u8, b: *mut V, fl: i32) -> i32;
    fn __xmknod(v: i32, p: *const u8, m: u32, d: *mut u64) -> i32;
    fn __xmknodat(v: i32, f: i32, p: *const u8, m: u32, d: *mut u64) -> i32;
}
"#;
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    for (name, needs, body) in funcs {
        if !libc.contains(needs) {
            continue;
        }
        sources.insert(
            name.to_string(),
            format!(
                "{decls}core::arch::global_asm!(\".hidden {name}\");\n#[unsafe(no_mangle)]\npub extern \"C\" fn {body}\n"
            ),
        );
    }
    // compiler-rt helpers that clang-built C calls and rustc's
    // compiler_builtins lacks.
    sources.insert("atomic".into(), crate::ATOMIC_RT.into());
    let a = target.arch();
    if matches!(a, "x86_64" | "i686" | "i586") {
        sources.insert("cpu_model".into(), include_str!("rt/cpu_model.rs").into());
    } else if a.starts_with("aarch64") || arm_or_thumb(a) {
        sources.insert(
            "clear_cache".into(),
            include_str!("rt/clear_cache.rs").into(),
        );
    }
    // On 32-bit ARM, compiler_builtins' unwind tables name Rust's personality
    // routine, which C programs linked without std lack. Nothing unwinds
    // through those helpers, so a weak one that fails (_URC_FAILURE) is
    // enough; std's own definition wins in Rust programs.
    if arm_or_thumb(a) {
        sources.insert("eh_personality".into(), ARM_EH_PERSONALITY.into());
        sources.insert("arm_sync".into(), crate::ARM_SYNC_RT.into());
    }
    for (name, asm) in arch.nonshared_asm {
        sources.insert(
            name.to_string(),
            format!("#![no_std]\ncore::arch::global_asm!({asm:?}, options(raw));\n"),
        );
    }
    let objs = std::thread::scope(|s| {
        let handles: Vec<_> = sources
            .iter()
            .map(|(name, src)| {
                s.spawn(move || tc.compile_obj(&target.triple, src, work, &format!("ns_{name}")))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    let members = objs
        .iter()
        .map(|o| {
            Ok((
                o.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(o)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    ar::write(&out.join("libc_nonshared.a"), &members, ar::Kind::Gnu)
}

/// A weak `rust_eh_personality` that fails (`_URC_FAILURE`), for 32-bit ARM
/// C programs linked without std, whose compiler_builtins unwind tables
/// name it. ARM code even on Thumb targets, like `__aeabi_read_tp`.
pub(crate) const ARM_EH_PERSONALITY: &str = "#![no_std]\ncore::arch::global_asm!(\".syntax unified\\n.arm\\n.weak rust_eh_personality\\n.hidden rust_eh_personality\\n.type rust_eh_personality,%function\\nrust_eh_personality:\\n  mov r0, #9\\n  bx lr\\n\", options(raw));\n";

/// The dynamic linker path executables for `target` request.
pub fn ldso(target: &Target) -> Result<&'static str> {
    Ok(target.gnu_arch()?.ldso)
}

#[cfg(test)]
mod tests {
    mod cabi;

    use super::*;

    fn libc_asm(arch: &str, v: GlibcVersion) -> String {
        let db = Header::parse(LINUX, "linux-gnu")
            .unwrap()
            .inflate()
            .unwrap();
        let libs = db
            .snapshot(arch, [v.major, v.minor, v.patch].map(u64::from))
            .unwrap();
        stub_asm(&libs["c"].exports, true)
    }

    #[test]
    fn merged_pthread_aliases_do_not_override_libc_defaults() {
        let asm = libc_asm("x86-linux-gnu", GlibcVersion::new(2, 34, 0));
        assert!(asm.contains("open64@@GLIBC_2.1,"));
        assert!(asm.contains("open64@GLIBC_2.2,"));
        assert!(asm.contains("pthread_atfork@GLIBC_2.0,"));
        assert!(!asm.contains("pthread_atfork@@"));
    }

    #[test]
    fn s390x_reverted_jump_buffer_versions_after_2_19() {
        let db = Header::parse(LINUX, "linux-gnu")
            .unwrap()
            .inflate()
            .unwrap();
        for minor in [19, 20, 21, 22, 33, 41] {
            let libs = db.snapshot("s390x-linux-gnu", [2, minor, 0]).unwrap();
            let libc = stub_asm(&libs["c"].exports, true);
            for name in [
                "setjmp",
                "_setjmp",
                "__sigsetjmp",
                "longjmp",
                "_longjmp",
                "siglongjmp",
                "getcontext",
                "__longjmp_chk",
            ] {
                let base = if name == "__longjmp_chk" { 11 } else { 2 };
                let (default, compat) = if minor == 19 { (19, base) } else { (base, 19) };
                assert!(libc.contains(&format!(", {name}@@GLIBC_2.{default},")));
                assert!(libc.contains(&format!(", {name}@GLIBC_2.{compat},")));
            }
            if minor < 34 {
                let pthread = stub_asm(&libs["pthread"].exports, true);
                for name in ["longjmp", "siglongjmp"] {
                    assert_eq!(
                        pthread.contains(&format!(", {name}@@GLIBC_2.19,")),
                        minor == 19
                    );
                    assert_eq!(
                        pthread.contains(&format!(", {name}@@GLIBC_2.2,")),
                        matches!(minor, 20 | 21)
                    );
                }
            }
        }
    }

    #[test]
    fn only_legacy_stdio_needs_an_export_from_the_executable() {
        let version = GlibcVersion::new(2, 17, 0);
        assert!(libc_asm("x86-linux-gnu", version).contains(".globl _IO_stdin_used"));
        assert!(!libc_asm("x86_64-linux-gnu", version).contains(".globl _IO_stdin_used"));
    }

    #[test]
    fn hurd_uses_its_own_thread_abi_and_headers() {
        for (triple, version) in [
            ("x86_64-unknown-hurd-gnu", "2.38"),
            ("i686-unknown-hurd-gnu", "2.12"),
        ] {
            let target = Target::parse(triple).unwrap();
            assert_eq!(target.pack_part(), "hurd");
            assert_eq!(target.clang_triple(), triple);
            assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 41, 0)));
            let (header, release) = selection(&target, false).unwrap();
            let db = header.inflate().unwrap();
            let libs = db
                .snapshot(target.gnu_arch().unwrap().abilists, release)
                .unwrap();
            assert!(
                stub_asm(&libs["pthread"].exports, target.is_64_bit())
                    .contains(&format!("pthread_create@@GLIBC_{version},"))
            );
            for pin in ["2.40", "2.42"] {
                assert!(
                    check_version(&Target::parse(&format!("{triple}.{pin}")).unwrap()).is_err()
                );
            }
        }
        assert!(Target::parse("aarch64-unknown-hurd-gnu").is_err());
    }

    #[test]
    fn riscv64_glibc_floors() {
        for (triple, floor, older) in [
            ("riscv64gc-unknown-linux-gnu", "2.29", "2.28"),
            ("riscv64a23-unknown-linux-gnu", "2.39", "2.38"),
        ] {
            let target = Target::parse(&format!("{triple}.{floor}")).unwrap();
            check_version(&target).unwrap();
            let old = Target::parse(&format!("{triple}.{older}")).unwrap();
            let err = check_version(&old).unwrap_err();
            assert!(err.to_string().contains(&format!("older than {floor}")));
        }
    }

    #[test]
    fn powerpc_uses_hard_float_snapshots_through_2_44() {
        let target = Target::parse("powerpc-unknown-linux-gnu").unwrap();
        assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 17, 0)));
        check_version(&target).unwrap();
        check_version(&Target::parse("powerpc-unknown-linux-gnu.2.44").unwrap()).unwrap();
        check_version(&Target::parse("powerpc64-unknown-linux-gnu.2.44").unwrap()).unwrap();
        let arch = target.gnu_arch().unwrap().abilists;
        let asm = libc_asm(arch, target.glibc().unwrap());
        assert!(asm.contains("__libc_start_main@@GLIBC_2.0"));
        assert!(asm.contains("clock_gettime@@GLIBC_2.17"));
        let asm = libc_asm(arch, GlibcVersion::new(2, 44, 0));
        for soft_float in ["__floatundidf", "__sim_round_mode", "__atomic_feholdexcept"] {
            assert!(
                !asm.contains(soft_float),
                "unexpected libc export {soft_float}"
            );
        }
    }

    #[test]
    fn picks_newest_version_up_to_the_target_as_default() {
        // memcpy got a new version in 2.14; the 2.2.5 one stays as a compat symbol.
        let new = libc_asm("x86_64-linux-gnu", GlibcVersion::new(2, 17, 0));
        assert!(new.contains("memcpy@@GLIBC_2.14"));
        assert!(new.contains("memcpy@GLIBC_2.2.5,"));
        // Functions added after the target version are absent.
        assert!(!new.contains("getrandom"));
        assert!(
            libc_asm("x86_64-linux-gnu", GlibcVersion::new(2, 25, 0))
                .contains("getrandom@@GLIBC_2.25")
        );
        // aarch64 starts at 2.17.
        assert!(
            libc_asm("aarch64-linux-gnu", GlibcVersion::new(2, 17, 0))
                .contains("memcpy@@GLIBC_2.17")
        );
        // 32-bit SPARC Linux is present in abilists from 2.17 through 2.44.
        check_version(&Target::parse("sparc-unknown-linux-gnu.2.17").unwrap()).unwrap();
        check_version(&Target::parse("sparc-unknown-linux-gnu.2.44").unwrap()).unwrap();
        assert!(
            libc_asm("sparc-linux-gnu", GlibcVersion::new(2, 17, 0))
                .contains("__libc_start_main@@GLIBC_2.0")
        );
    }
}
