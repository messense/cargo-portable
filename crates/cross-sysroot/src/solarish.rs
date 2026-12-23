//! illumos and Solaris sysroots: stub shared libraries generated from the
//! illumos dynamic symbols or ARM64 source mapfiles, plus `crt1.o` and
//! `crtbegin.o`. Solaris 11.4 runs binaries linked against them, as it does
//! older Solaris builds: both descend from OpenSolaris. As for the other
//! ELF targets, `rustc` assembles the stubs. Only SPARC requires mold.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::elf::{self, Stubs};
use crate::target::{Libc, Solarish, Target};
use crate::toolchain::Toolchain;

/// Each library's exported functions and objects, from
/// `scripts/update-illumos-stubs.py`.
pub static SYMBOLS: &str = include_str!("../data/illumos.symbols");

pub(crate) fn symbols(arch: &str) -> &'static str {
    match arch {
        "aarch64" => include_str!("../data/illumos-arm64.symbols"),
        _ => SYMBOLS,
    }
}

/// XPG7 names that Rust's libc crate links on Solaris 11.4 but illumos lacks.
const SOLARIS_LIBC: &[&str] = &[
    "__confstr_xpg7",
    "__pthread_kill_xpg7",
    "__strftime_xpg7",
    "__sysconf_xpg7",
    "__xnet7_socket",
];

/// Objects `crt1.o` defines, as `values-Xa.o` and `values-xpg6.o` do. libc
/// and libm read them to choose between historical and C99 behavior.
const CRT_OBJECTS: &[&str] = &["_lib_version", "__xpg4", "__xpg6"];

/// The amd64 dynamic linker path.
pub const LDSO: &str = "/usr/lib/amd64/ld.so.1";

/// The interpreter requested by a dynamically linked executable.
pub fn ldso(target: &Target) -> &'static str {
    match target.arch() {
        "aarch64" => "/usr/lib/ld.so.1",
        "sparcv9" => "/usr/lib/sparcv9/ld.so.1",
        _ => LDSO,
    }
}

/// A library's `(name, object size)` pairs, with no size for functions.
type Symbols = Vec<(&'static str, Option<u64>)>;

/// The target's libraries by soname.
fn libraries(isa: &str) -> Result<Vec<(&'static str, Symbols)>> {
    let mut libs: Vec<(&str, Symbols)> = Vec::new();
    for line in symbols(isa).lines().filter(|l| !l.starts_with('#')) {
        if let Some(soname) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            libs.push((soname, Vec::new()));
            continue;
        }
        let line = match line.split_once(':') {
            Some((arch, symbol)) if arch == isa => symbol,
            Some(_) => continue,
            None => line,
        };
        let (_, syms) = libs.last_mut().context("illumos.symbols: no library")?;
        syms.push(match line.split_once(' ') {
            Some((name, size)) => (name, Some(size.parse()?)),
            None => (line, None),
        });
    }
    Ok(libs)
}

/// The stub assembly for one library.
fn stub_asm(syms: &[(&str, Option<u64>)], is_libc: bool, solaris: bool) -> String {
    let mut s = String::from(".text\n");
    let extra = if is_libc && solaris {
        SOLARIS_LIBC
    } else {
        &[]
    };
    for name in syms
        .iter()
        .filter(|s| s.1.is_none())
        .map(|s| s.0)
        .chain(extra.iter().copied())
    {
        elf::function(&mut s, name);
    }
    s.push_str(".data\n");
    if is_libc {
        // Referring to them puts crt1.o's definitions in the executable's
        // dynamic symbol table, so libc and libm see them.
        for name in CRT_OBJECTS {
            let _ = writeln!(s, ".balign 8\n.globl {name}\n.quad {name}");
        }
    }
    for &(name, size) in syms {
        let Some(size) = size else { continue };
        if CRT_OBJECTS.contains(&name) {
            continue;
        }
        elf::object(&mut s, name, size, size.max(1));
    }
    s.push_str(".section .note.GNU-stack,\"\",%progbits\n");
    s
}

/// Build a complete sysroot for an illumos or Solaris `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let solaris = target.libc == Libc::Solarish(Solarish::Solaris);
    let work_dir = out.join("work");
    let work = work_dir.as_path();
    fs::create_dir_all(work)?;

    let stubs = Stubs {
        tc,
        target,
        work,
        out,
    };
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    let isa = match target.arch() {
        "x86_64" => "amd64",
        arch => arch,
    };
    if isa == "aarch64" {
        // Braich's libposix4.so is a symlink to librt.so.1.
        fs::write(out.join("libposix4.so"), "INPUT ( librt.so.1 )\n")?;
        // rustc requests -lssp, but this libc exports both stack protector symbols.
        fs::write(out.join("libssp.so"), "INPUT ( libc.so.1 )\n")?;
    }
    for (soname, syms) in libraries(isa)? {
        let name = soname
            .split_once(".so")
            .context("illumos.symbols: bad soname")?
            .0;
        let script = if name == "libc" {
            format!("GROUP ( {soname} libc_nonshared.a )\n")
        } else {
            format!("INPUT ( {soname} )\n")
        };
        fs::write(out.join(format!("{name}.so")), script)?;
        let asm = stub_asm(&syms, name == "libc", solaris);
        jobs.push(Box::new(move || {
            stubs.link(&format!("stub_{name}"), &asm, soname, None)
        }));
    }
    jobs.push(Box::new(|| {
        let obj = tc.compile_obj(&target.triple, crate::ATOMIC_RT, work, "atomic")?;
        crate::ar::write(
            &out.join("libc_nonshared.a"),
            &[("atomic.o".into(), fs::read(obj)?)],
            crate::ar::Kind::Gnu,
        )
    }));
    jobs.push(Box::new(|| {
        let mut gcc = crate::target::GCC_S.to_vec();
        if isa == "aarch64" {
            gcc.push(("__register_frame", "GCC_3.0"));
        }
        stubs.gcc_stub(&gcc)
    }));
    jobs.push(Box::new(|| {
        let obj = tc.compile_obj(&target.triple, CRT1, work, "crt1")?;
        fs::copy(obj, out.join("crt1.o"))?;
        let obj = tc.assemble(&target.triple, &elf::dso_handle(true), work, "crtbegin")?;
        fs::copy(obj, out.join("crtbegin.o"))?;
        Ok(())
    }));
    elf::run_jobs(jobs)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// illumos' `crt1.o` (usr/src/lib/crt): `_start` passes argc, argv and
/// ld.so.1's exit handler to `_start_crt`, which registers the handler,
/// sets `_environ` and `___Argv` and runs main. ld.so.1 runs the executable's init and
/// fini arrays; there is no `_init` to call, as no object here has an
/// `.init` section. It also defines the objects of `values-Xa.o` and
/// `values-xpg6.o`, which GCC and Clang link by default.
const CRT1: &str = r#"#![no_std]
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".text",
    ".globl _start",
    ".type _start, @function",
    "_start:",
    "pushq $0",
    "pushq $0",
    "movq %rsp, %rbp",
    "andq $-16, %rsp",
    "movq 16(%rbp), %rdi",
    "leaq 24(%rbp), %rsi",
    // ld.so.1's exit handler is already in %rdx.
    "call _start_crt",
    "hlt",
    ".size _start, . - _start",
    ".hidden _start_crt",
    ".section .note.GNU-stack,\"\",%progbits",
    options(att_syntax, raw)
);
// lib/crt/aarch64/mach-crt1.S: preserve the loader's finalizer in x2.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".text",
    ".globl _start",
    ".type _start, %function",
    "_start:",
    "stp xzr, xzr, [sp, #-16]!",
    "mov x29, sp",
    "ldr x0, [sp, #16]",
    "add x1, sp, #24",
    "bl _start_crt",
    "brk #0",
    ".size _start, . - _start",
    ".hidden _start_crt",
    options(raw)
);
// illumos lib/crt/sparc/mach-crt1.S: argc follows the 128-byte register
// window at the V9 stack bias (2047). Reserve six outgoing argument slots.
#[cfg(target_arch = "sparc64")]
core::arch::global_asm!(
    ".text",
    ".align 4",
    ".globl _start",
    ".type _start, %function",
    "_start:",
    "clr %fp",
    "add %sp, 2175, %l0",
    "sub %sp, 48, %sp",
    "ldx [%l0], %o0",
    "add %l0, 8, %o1",
    "call _start_crt",
    "mov %g1, %o2", // ld.so.1's exit handler, in the delay slot.
    ".size _start, . - _start",
    ".hidden _start_crt",
    ".section .note.GNU-stack,\"\",%progbits",
    options(raw)
);
type F = unsafe extern "C" fn();
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8) -> i32;
    fn exit(code: i32) -> !;
    fn atexit(f: F) -> i32;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn __fpstart();
    #[cfg(target_arch = "aarch64")]
    fn __register_frame(start: *const u8);
    #[cfg(target_arch = "aarch64")]
    static __eh_start: u8;
    static mut _environ: *mut *mut u8;
    static mut ___Argv: *mut *mut u8;
}
/// `ansi_1`: math errors set errno without calling matherr.
#[unsafe(no_mangle)]
pub static _lib_version: i32 = 1;
#[unsafe(no_mangle)]
pub static mut __xpg4: i32 = 1;
/// `_C99SUSv3_mode_ON`.
#[unsafe(no_mangle)]
pub static mut __xpg6: u32 = 0xffff;
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start_crt(argc: i32, argv: *mut *mut u8, exit_handler: Option<F>) -> ! {
    unsafe {
        if let Some(f) = exit_handler {
            atexit(f);
        }
        _environ = argv.add(argc as usize + 1);
        ___Argv = argv;
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        __fpstart();
        // Braich's libgcc_s does not discover the executable's FDEs via PT_GNU_EH_FRAME.
        #[cfg(target_arch = "aarch64")]
        __register_frame(&raw const __eh_start);
        exit(main(argc, argv, _environ))
    }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_lists() {
        let libs = libraries("amd64").unwrap();
        let find = |soname: &str, name: &str| {
            libs.iter()
                .find(|l| l.0 == soname)
                .and_then(|l| l.1.iter().find(|s| s.0 == name))
                .map(|s| s.1)
        };
        assert_eq!(find("libc.so.1", "pthread_create"), Some(None));
        assert_eq!(find("libc.so.1", "_iob"), Some(Some(2560)));
        assert_eq!(find("libsocket.so.1", "accept4"), Some(None));
        // SUNWprivate, but <assert.h> calls it.
        assert_eq!(find("libc.so.1", "__assert_c99"), Some(None));
        assert_eq!(find("libc.so.1", "__flt_rounds"), Some(Some(4)));
        assert_eq!(find("libc.so.1", "_Qp_mul"), None);

        let libs = libraries("sparcv9").unwrap();
        let libc = &libs.iter().find(|l| l.0 == "libc.so.1").unwrap().1;
        assert!(libc.contains(&("_sys_fpelist", Some(64))));
        assert!(libc.contains(&("__flt_rounds", None)));
        assert!(libc.contains(&("_Qp_mul", None)));
        assert!(!libc.contains(&("__fpstart", None)));

        let libs = libraries("aarch64").unwrap();
        let libc = &libs.iter().find(|l| l.0 == "libc.so.1").unwrap().1;
        assert!(libc.contains(&("__fpstart", None)));
        assert!(libc.contains(&("__flt_rounds", None)));
        assert!(libc.contains(&("_sys_fpelist", Some(64))));
        assert!(!libc.contains(&("_Qp_mul", None)));
        let libm = &libs.iter().find(|l| l.0 == "libm.so.0").unwrap().1;
        assert!(libm.contains(&("signgam", Some(4))));
        assert!(libm.contains(&("fmal", None)));
        assert!(!libm.contains(&("_isnand", None)));
    }

    #[test]
    fn libc_stub_leaves_crt_objects_to_the_executable() {
        let zero = stub_asm(&[("empty", Some(0))], false, false);
        assert!(zero.contains(".size empty, 0\nempty: .fill 1, 1, 0"));
        let libs = libraries("amd64").unwrap();
        let libc = &libs.iter().find(|l| l.0 == "libc.so.1").unwrap().1;
        let asm = stub_asm(libc, true, false);
        assert!(asm.contains(".globl __xpg4\n.quad __xpg4\n"));
        assert!(!asm.contains("__xpg4:"));
        assert!(!asm.contains("__sysconf_xpg7"));
        assert!(stub_asm(libc, true, true).contains("__sysconf_xpg7:"));
    }
}
