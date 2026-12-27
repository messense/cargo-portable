//! illumos and Solaris sysroots: stub shared libraries generated from the
//! illumos CABI v2 database (amd64 sysroot exports, SPARC V9 libc mapfile
//! differences, and ARM64 Braich mapfiles), plus `crt1.o` and `crtbegin.o`.
//! Solaris 11.4 runs binaries linked against them, as it does older Solaris
//! builds: both descend from OpenSolaris. As for the other ELF targets,
//! `rustc` assembles the stubs. Only SPARC requires mold.

use std::fs;
use std::path::Path;

use anyhow::Result;

use crate::cabi::{self, Export, Header, Kind};
use crate::elf::{self, Stubs};
use crate::target::{Libc, Solarish, Target};
use crate::toolchain::Toolchain;

/// The illumos CABI v2 database covering `aarch64`, `amd64`, and `sparcv9`.
pub(crate) static ABI: &[u8] = include_bytes!("../data/illumos.cabi");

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

/// The `libc.so.1` stub assembly, referencing `CRT_OBJECTS` so `crt1.o`'s
/// definitions land in the executable's dynamic symbol table.
fn libc_stub(mut exports: Vec<Export<'_>>, solaris: bool) -> String {
    exports.retain(|e| !CRT_OBJECTS.contains(&e.name));
    if solaris {
        for &name in SOLARIS_LIBC {
            if !exports.iter().any(|e| e.name == name) {
                exports.push(Export {
                    name,
                    version: None,
                    kind: Kind::Function,
                    weak: false,
                    default: false,
                    protected: false,
                    storage: None,
                });
            }
        }
        exports.sort_by_key(|e| e.name);
    }
    cabi::stub_asm(&exports, true, CRT_OBJECTS)
}

/// Build a complete sysroot for an illumos or Solaris `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let solaris = target.libc == Libc::Solarish(Solarish::Solaris);
    let isa = match target.arch() {
        "x86_64" => "amd64",
        arch => arch,
    };
    let db = Header::parse(ABI, "illumos")?.inflate()?;
    let snapshot = db.snapshot(isa, [0, 0, 0])?;
    let reserved: &[&str] = if isa == "aarch64" {
        &["libposix4.so", "libssp.so"]
    } else {
        &[]
    };
    cabi::check_outputs(&snapshot, |_, _| true, reserved)?;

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
    if isa == "aarch64" {
        // Braich's libposix4.so is a symlink to librt.so.1.
        fs::write(out.join("libposix4.so"), "INPUT ( librt.so.1 )\n")?;
        // rustc requests -lssp, but this libc exports both stack protector symbols.
        fs::write(out.join("libssp.so"), "INPUT ( libc.so.1 )\n")?;
    }
    for (name, lib) in snapshot {
        let soname = lib.soname;
        let script = if name == "c" {
            format!("GROUP ( {soname} libc_nonshared.a )\n")
        } else {
            format!("INPUT ( {soname} )\n")
        };
        fs::write(out.join(format!("lib{name}.so")), script)?;
        let asm = if name == "c" {
            libc_stub(lib.exports, solaris)
        } else {
            cabi::stub_asm(&lib.exports, true, &[])
        };
        jobs.push(Box::new(move || {
            stubs.link(&format!("stub_{name}"), &asm, soname, None)
        }));
    }
    jobs.push(Box::new(|| {
        let atomic = crate::runtime::ATOMIC;
        let obj = tc.compile_obj(&target.triple, atomic.src, work, atomic.name)?;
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
    fn symbol_lists_and_sonames() -> Result<()> {
        let db = Header::parse(ABI, "illumos")?.inflate()?;
        let amd64 = db.snapshot("amd64", [0, 0, 0])?;
        assert_eq!(amd64["c"].soname, "libc.so.1");
        assert_eq!(amd64["m"].soname, "libm.so.2");
        assert_eq!(amd64["posix4"].soname, "libposix4.so.1");
        assert_eq!(amd64["ssp"].soname, "libssp.so.0");
        fn find<'a>(
            libs: &'a std::collections::BTreeMap<&str, cabi::Library<'a>>,
            lib: &str,
            name: &str,
        ) -> Option<&'a Export<'a>> {
            libs.get(lib)
                .and_then(|l| l.exports.iter().find(|e| e.name == name))
        }
        assert_eq!(
            find(&amd64, "c", "pthread_create").unwrap().kind,
            Kind::Function
        );
        assert_eq!(find(&amd64, "c", "_iob").unwrap().kind, Kind::Object(2560));
        cabi::assert_shared(&amd64["c"].exports, "environ", "_environ");
        assert_eq!(
            find(&amd64, "socket", "accept4").unwrap().kind,
            Kind::Function
        );
        // SUNWprivate, but <assert.h> calls it.
        assert_eq!(
            find(&amd64, "c", "__assert_c99").unwrap().kind,
            Kind::Function
        );
        assert_eq!(
            find(&amd64, "c", "__flt_rounds").unwrap().kind,
            Kind::Object(4)
        );
        assert!(find(&amd64, "c", "_Qp_mul").is_none());

        let sparc = db.snapshot("sparcv9", [0, 0, 0])?;
        assert_eq!(sparc["m"].soname, "libm.so.2");
        assert_eq!(
            find(&sparc, "c", "_sys_fpelist").unwrap().kind,
            Kind::Object(64)
        );
        assert_eq!(
            find(&sparc, "c", "__flt_rounds").unwrap().kind,
            Kind::Function
        );
        assert_eq!(find(&sparc, "c", "_Qp_mul").unwrap().kind, Kind::Function);
        cabi::assert_shared(&sparc["c"].exports, "environ", "_environ");
        assert!(find(&sparc, "c", "__fpstart").is_none());

        let arm64 = db.snapshot("aarch64", [0, 0, 0])?;
        assert_eq!(arm64["m"].soname, "libm.so.0");
        assert!(!arm64.contains_key("posix4"));
        assert!(!arm64.contains_key("ssp"));
        assert_eq!(find(&arm64, "c", "__fpstart").unwrap().kind, Kind::Function);
        assert_eq!(
            find(&arm64, "c", "__flt_rounds").unwrap().kind,
            Kind::Function
        );
        assert_eq!(
            find(&arm64, "c", "_sys_fpelist").unwrap().kind,
            Kind::Object(64)
        );
        assert!(find(&arm64, "c", "_Qp_mul").is_none());
        assert_eq!(find(&arm64, "m", "signgam").unwrap().kind, Kind::Object(4));
        assert_eq!(find(&arm64, "m", "fmal").unwrap().kind, Kind::Function);
        assert!(find(&arm64, "m", "_isnand").is_none());
        Ok(())
    }

    #[test]
    fn libc_stub_leaves_crt_objects_to_the_executable() -> Result<()> {
        let zero = cabi::stub_asm(
            &[Export {
                name: "empty",
                version: None,
                kind: Kind::Object(0),
                weak: false,
                default: false,
                protected: false,
                storage: None,
            }],
            true,
            &[],
        );
        assert!(zero.contains(".size empty, 0\nempty: .fill 1, 1, 0"));
        let db = Header::parse(ABI, "illumos")?.inflate()?;
        let libc = db.snapshot("amd64", [0, 0, 0])?.remove("c").unwrap();
        let asm = libc_stub(libc.exports.clone(), false);
        assert!(asm.contains(".globl __xpg4\n.quad __xpg4\n"));
        assert!(!asm.contains("__xpg4:"));
        assert!(!asm.contains("__sysconf_xpg7"));
        assert!(libc_stub(libc.exports, true).contains("__sysconf_xpg7:"));
        Ok(())
    }
}
