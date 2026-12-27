//! BSD startup objects (`Scrt1.o` and `crtbeginS.o`) and OS identity ELF notes.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::Result;

use super::{freebsd, start};
use crate::elf;
use crate::target::{Bsd, Target};
use crate::toolchain::Toolchain;

/// `Scrt1.o`: the OS's `_start` for PIE executables, `environ` and
/// `__progname`, and the ELF note the kernel and ld.so identify the OS by.
/// `crtbeginS.o`: a hidden `__dso_handle`.
pub(super) fn build_crt(
    tc: &Toolchain,
    target: &Target,
    os: Bsd,
    ptr64: bool,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let (word, size) = if ptr64 { (".quad", 8) } else { (".long", 4) };
    let (major, minor) = target.bsd_version().unwrap();
    let legacy = os == Bsd::FreeBsd && major == 13 && target.arch() == "x86_64";
    let start = if legacy {
        ""
    } else {
        start::start_asm(target, os)?
    };
    let note = match os {
        // NT_FREEBSD_ABI_TAG with __FreeBSD_version, as crtbrand.S, and
        // NT_FREEBSD_NOINIT_TAG: _start does not run the init arrays,
        // ld-elf.so.1 does.
        Bsd::FreeBsd => format!(
            ".section .note.tag,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"FreeBSD\"\n.long {}\n\
             .long 8, 4, 2\n.asciz \"FreeBSD\"\n.long 0\n",
            // releng/13.0 lib/csu/common/crtbrand.S pins the release ABI.
            if major == 13 {
                1_300_139
            } else {
                u32::from(major) * 100_000 + 500
            }
        ),
        // NetBSD's sysident.S: the OS version and the PaX notes.
        Bsd::NetBsd => format!(
            ".section .note.netbsd.ident,\"a\",%note\n.p2align 2\n.long 7, 4, 1\n.asciz \"NetBSD\"\n.p2align 2\n.long {}\n\
             .section .note.netbsd.pax,\"a\",%note\n.p2align 2\n.long 4, 4, 3\n.asciz \"PaX\"\n.long 0\n",
            u32::from(major) * 100_000_000 + u32::from(minor) * 1_000_000
        ),
        Bsd::DragonFly => unreachable!(),
        // OpenBSD's crt0: the ident note.
        Bsd::OpenBsd => {
            ".section .note.openbsd.ident,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"OpenBSD\"\n.long 0\n"
                .to_string()
        }
    };
    let data = if os != Bsd::FreeBsd {
        // NETBSD_START defines them. On OpenBSD, ld.so and libc do, and
        // _csu_finish sets them.
        String::new()
    } else {
        format!(
            ".data\n.balign {size}\n.globl environ\n.type environ, %object\n.size environ, {size}\nenviron: {word} 0\n\
         .globl __progname\n.type __progname, %object\n.size __progname, {size}\n__progname: {word} .Lempty\n\
         .section .rodata\n.Lempty: .byte 0\n"
        )
    };
    let asm = format!(
        "core::arch::global_asm!({:?}, options(raw));\n",
        format!("{start}\n{data}{note}.section .note.GNU-stack,\"\",%progbits\n")
    );
    let src = match (os, target.arch()) {
        (Bsd::NetBsd, _) => format!("{NETBSD_START}{asm}"),
        (Bsd::OpenBsd, _) => format!("{OPENBSD_START}{asm}"),
        (Bsd::FreeBsd, _) if legacy => format!("{}{asm}", freebsd::AMD64_13_START),
        (Bsd::FreeBsd, "powerpc" | "powerpc64" | "powerpc64le" | "armv6" | "armv7") => {
            format!("{FREEBSD_REGISTER_START}{asm}")
        }
        (Bsd::FreeBsd, _) => format!("#![no_std]\n{asm}"),
        (Bsd::DragonFly, _) => unreachable!(),
    };
    let obj = tc.compile_obj(&target.triple, &src, work, "Scrt1")?;
    fs::copy(obj, out.join("Scrt1.o"))?;

    let mut dso = elf::dso_handle(ptr64);
    if os == Bsd::OpenBsd {
        // The stack protector's canary on OpenBSD, which ld.so fills with
        // random data (crtbeginS.c).
        let _ = write!(
            dso,
            ".section .openbsd.randomdata,\"aw\",%progbits\n.balign {size}\n.globl __guard_local\n.hidden __guard_local\n.type __guard_local, %object\n.size __guard_local, {size}\n__guard_local: {word} 0\n"
        );
    }
    if os == Bsd::NetBsd {
        elf::frame_crt(tc, target, work, out, ptr64, &dso)?;
    } else {
        let obj = tc.assemble(&target.triple, &dso, work, "crtbeginS")?;
        fs::copy(obj, out.join("crtbeginS.o"))?;
    }
    Ok(())
}

/// FreeBSD's lib/csu/powerpc{,64}/crt1_c.c. ARM's entry shim arranges
/// the same arguments, while Rust supplies the ELFv2 TOC setup on PPC64.
const FREEBSD_REGISTER_START: &str = r#"#![no_std]
type F = unsafe extern "C" fn();
type Main = unsafe extern "C" fn(i32, *mut *mut u8, *mut *mut u8) -> i32;
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, env: *mut *mut u8) -> i32;
    fn __libc_start1(argc: i32, argv: *mut *mut u8, env: *mut *mut u8, cleanup: Option<F>, main: Main) -> !;
}
#[unsafe(no_mangle)] pub static mut __ps_strings: *mut u8 = core::ptr::null_mut();
#[cfg_attr(target_arch = "arm", unsafe(export_name = "__start"))]
#[cfg_attr(not(target_arch = "arm"), unsafe(no_mangle))]
pub unsafe extern "C" fn _start(argc: i32, argv: *mut *mut u8, env: *mut *mut u8, _obj: *const u8, cleanup: Option<F>, ps_strings: *mut u8) -> ! {
    unsafe {
        if !ps_strings.is_null() {
            __ps_strings = ps_strings;
        }
        __libc_start1(argc, argv, env, cleanup, main)
    }
}
"#;

/// OpenBSD's `___start` (lib/csu/crt0.c) for dynamically linked
/// executables, whose init arrays ld.so runs: `_csu_finish` sets `environ`
/// and `__progname` and registers ld.so's cleanup.
const OPENBSD_START: &str = r#"
#![no_std]
type F = unsafe extern "C" fn();
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8) -> i32;
    fn exit(code: i32) -> !;
    fn _csu_finish(argv: *mut *mut u8, envp: *mut *mut u8, cleanup: Option<F>) -> *mut *mut *mut u8;
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ___start(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8, cleanup: Option<F>) -> ! {
    unsafe {
        let environ = _csu_finish(argv, envp, cleanup);
        exit(main(argc, argv, *environ))
    }
}
"#;

/// NetBSD's `___start` (lib/csu/common/crt0-common.c) for dynamically
/// linked executables, where ld.elf_so has relocated everything: set
/// `environ` and `__progname`, run the init arrays, register the fini array
/// and ld.elf_so's cleanup, and exit with main's result. The executable
/// defines `environ`, `__progname` and `__ps_strings`, which libc refers to.
const NETBSD_START: &str = r#"
#![no_std]
type F = unsafe extern "C" fn();
#[repr(C)]
pub struct PsStrings { argv: *mut *mut u8, argc: i32, envp: *mut *mut u8, nenv: i32 }
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8) -> i32;
    fn exit(code: i32) -> !;
    fn atexit(f: F) -> i32;
    fn _libc_init();
    static __preinit_array_start: F; static __preinit_array_end: F;
    static __init_array_start: F; static __init_array_end: F;
    static __fini_array_start: F; static __fini_array_end: F;
}
static mut EMPTY: [u8; 1] = [0];
#[unsafe(no_mangle)] pub static mut environ: *mut *mut u8 = core::ptr::null_mut();
#[unsafe(no_mangle)] pub static mut __progname: *mut u8 = &raw mut EMPTY as *mut u8;
#[unsafe(no_mangle)] pub static mut __ps_strings: *mut PsStrings = core::ptr::null_mut();
unsafe fn run(start: *const F, end: *const F) {
    let mut p = start;
    while p < end { unsafe { (*p)(); p = p.add(1); } }
}
unsafe extern "C" fn finiarray() {
    unsafe { run(&raw const __fini_array_start, &raw const __fini_array_end) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ___start(cleanup: Option<F>, ps: *mut PsStrings) -> ! {
    unsafe {
        __ps_strings = ps;
        environ = (*ps).envp;
        let arg0 = *(*ps).argv;
        if !arg0.is_null() {
            __progname = arg0;
            let mut c = arg0;
            while *c != 0 { if *c == b'/' { __progname = c.add(1); } c = c.add(1); }
        }
        _libc_init();
        run(&raw const __preinit_array_start, &raw const __preinit_array_end);
        if let Some(f) = cleanup { atexit(f); }
        atexit(finiarray);
        run(&raw const __init_array_start, &raw const __init_array_end);
        exit(main((*ps).argc, (*ps).argv, environ))
    }
}
"#;
