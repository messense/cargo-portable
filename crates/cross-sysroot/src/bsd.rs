//! DragonFly uses upstream CRT sources and maps (see `dragonfly`).
//! FreeBSD, NetBSD and OpenBSD sysroots: stub shared libraries generated
//! from CABI release snapshots, plus `Scrt1.o` and `crtbeginS.o`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::cabi::{self, Header};
use crate::elf::{self, Stubs};
use crate::target::{Bsd, Target};
use crate::toolchain::Toolchain;

mod dragonfly;
mod freebsd;
mod start;

/// The CABI database for `os`, empty for DragonFly which has none.
pub(crate) fn database(os: Bsd) -> &'static [u8] {
    match os {
        Bsd::FreeBsd => include_bytes!("../data/freebsd.cabi"),
        Bsd::NetBsd => include_bytes!("../data/netbsd.cabi"),
        Bsd::OpenBsd => include_bytes!("../data/openbsd.cabi"),
        Bsd::DragonFly => &[],
    }
}

fn family(os: Bsd) -> &'static str {
    match os {
        Bsd::FreeBsd => "freebsd",
        Bsd::NetBsd => "netbsd",
        Bsd::OpenBsd => "openbsd",
        Bsd::DragonFly => "dragonfly",
    }
}

/// The dynamic linker path executables for `os` request.
pub fn ldso(os: Bsd) -> &'static str {
    match os {
        Bsd::FreeBsd => "/libexec/ld-elf.so.1",
        Bsd::NetBsd => "/usr/libexec/ld.elf_so",
        Bsd::OpenBsd => "/usr/libexec/ld.so",
        Bsd::DragonFly => "/usr/libexec/ld-elf.so.2",
    }
}

/// A library of one OS and its soname version.
struct Lib {
    name: &'static str,
    sover: u8,
}

const fn lib(name: &'static str, sover: u8) -> Lib {
    Lib { name, sover }
}

/// OpenBSD bumps soname minor versions often. Its loader resolves
/// `lib<name>.so` to the newest version.
fn libs(os: Bsd) -> &'static [Lib] {
    const FREEBSD: &[Lib] = &[
        lib("m", 5),
        lib("stdthreads", 0),
        lib("thr", 3),
        lib("c", 7),
        lib("dl", 1),
        lib("rt", 1),
        lib("ld", 1),
        lib("util", 9),
        lib("execinfo", 1),
        lib("sys", 7),
        lib("geom", 5),
        lib("kvm", 7),
        lib("memstat", 3),
        lib("devstat", 7),
        lib("procstat", 1),
    ];
    const NETBSD: &[Lib] = &[
        lib("m", 0),
        lib("pthread", 1),
        lib("c", 12),
        lib("rt", 1),
        lib("ld", 0),
        lib("util", 7),
        lib("execinfo", 0),
    ];
    const OPENBSD: &[Lib] = &[
        lib("m", 0),
        lib("pthread", 0),
        lib("c", 0),
        lib("ld", 0),
        lib("util", 0),
        lib("execinfo", 0),
    ];
    match os {
        Bsd::FreeBsd => FREEBSD,
        Bsd::NetBsd => NETBSD,
        Bsd::OpenBsd => OPENBSD,
        Bsd::DragonFly => &[],
    }
}

/// FreeBSD shares the ARM hard-float snapshot; NetBSD's ARM exports differ.
fn abilists_target(target: &Target, os: Bsd) -> String {
    let arch = match target.arch() {
        "i686" | "i586" => "x86",
        "riscv64gc" => "riscv64",
        "armv6" | "armv7" if os == Bsd::FreeBsd => "arm",
        a => a,
    };
    let abi = match arch {
        "arm" | "armv6" | "armv7" | "powerpc" => "eabihf",
        "mipsel" => "eabi",
        _ => "none",
    };
    format!("{arch}-{}-{abi}", family(os))
}

fn select(target: &Target, os: Bsd) -> Result<(Header<'static>, String, [u64; 3])> {
    let header = Header::parse(database(os), family(os))?;
    let key = abilists_target(target, os);
    let (major, minor) = target.bsd_version().context("not a BSD target")?;
    if os == Bsd::FreeBsd && major < 14 {
        bail!("{target} requires FreeBSD 14 or newer for __libc_start1 (FBSD_1.7)");
    }
    let want = [u64::from(major), u64::from(minor), 0];
    let release = header
        .releases
        .iter()
        .copied()
        .rev()
        .find(|&r| r <= want && header.cell(&key, r).is_ok())
        .with_context(|| format!("{target} is older than every release available for `{key}`"))?;
    Ok((header, key, release))
}

/// Validate the architecture and release without building linker stubs.
pub fn check_target(target: &Target) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    if os == Bsd::DragonFly {
        // Target::parse admits only the single release and architecture.
        return Ok(());
    }
    select(target, os).map(|_| ())
}

fn write_link_script(out: &Path, name: &str, soname: &str) -> Result<()> {
    let script = if name == "c" {
        format!("GROUP ( {soname} libc_nonshared.a )\n")
    } else {
        format!("INPUT ( {soname} )\n")
    };
    fs::write(out.join(format!("lib{name}.so")), script)?;
    Ok(())
}

/// Generate the assembly and version script from the same filtered exports.
fn stub(os: Bsd, name: &str, mut exports: Vec<cabi::Export<'_>>, ptr64: bool) -> (String, String) {
    if os == Bsd::FreeBsd {
        exports.retain(|e| freebsd::expose(name, e));
    }
    let script = cabi::version_script(exports.iter().filter_map(|e| e.version));
    // Refer to Scrt1.o's definitions so they appear in the executable's dynsym.
    let refs: &[&str] = if os == Bsd::FreeBsd && name == "c" {
        &["__progname", "environ"]
    } else {
        &[]
    };
    (cabi::stub_asm(&exports, ptr64, refs), script)
}

/// Build a complete sysroot for a BSD `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    if os == Bsd::DragonFly {
        return dragonfly::build(tc, target, out);
    }
    let (header, key, release) = select(target, os)?;
    elf::check_linker(target)?;
    let db = header.inflate()?;
    let mut snapshot = db.snapshot(&key, release)?;
    let ptr64 = target.is_64_bit();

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
    for l in libs(os) {
        let name = l.name;
        // Library presence is release-specific (e.g. libsys from FreeBSD 15).
        let Some(exports) = snapshot.remove(name) else {
            continue;
        };
        let (asm, script) = stub(os, name, exports, ptr64);
        let map = if script.is_empty() {
            None
        } else {
            let file = format!("lib{name}.map");
            fs::write(work.join(&file), script)?;
            Some(file)
        };
        let sover = if os == Bsd::FreeBsd && name == "util" && release[0] >= 15 {
            10
        } else {
            l.sover
        };
        let soname = match (os, l.name) {
            (Bsd::FreeBsd, "ld") => "ld-elf.so.1".to_string(),
            (Bsd::NetBsd, "ld") => "ld.elf_so".to_string(),
            (Bsd::OpenBsd, "ld") => "ld.so".to_string(),
            (Bsd::OpenBsd, n) => format!("lib{n}.so"),
            (_, n) => format!("lib{n}.so.{sover}"),
        };
        if soname != format!("lib{}.so", l.name) && l.name != "ld" {
            write_link_script(out, l.name, &soname)?;
        }
        jobs.push(Box::new(move || {
            stubs.link(&format!("stub_{name}"), &asm, &soname, map.as_deref())
        }));
    }
    match os {
        // FreeBSD's libpthread is libthr.
        Bsd::FreeBsd => fs::write(out.join("libpthread.so"), "INPUT ( libthr.so.3 )\n")?,
        // OpenBSD has no librt or libdl: both are in libc.
        Bsd::OpenBsd => {
            for l in ["rt", "dl"] {
                crate::ar::write(&out.join(format!("lib{l}.a")), &[], crate::ar::Kind::Gnu)?;
            }
        }
        Bsd::NetBsd => {
            crate::ar::write(&out.join("libdl.a"), &[], crate::ar::Kind::Gnu)?;
        }
        Bsd::DragonFly => unreachable!(),
    }
    jobs.push(Box::new(|| build_nonshared(tc, target, os, work, out)));
    jobs.push(Box::new(|| build_unwinder(stubs, os)));
    jobs.push(Box::new(|| build_crt(tc, target, os, ptr64, work, out)));
    elf::run_jobs(jobs)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

fn build_nonshared(
    tc: &Toolchain,
    target: &Target,
    os: Bsd,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let mut members = vec![("atomic", crate::ATOMIC_RT)];
    if os == Bsd::FreeBsd && target.arch() == "aarch64" {
        members.push(("clear_cache", include_str!("rt/clear_cache.rs")));
    }
    // OpenBSD's cc links these from libcompiler_rt.a, as does rustc's
    // compiler_builtins, and its libc.so has no linker script to group
    // a libc_nonshared.a.
    let name = if os == Bsd::OpenBsd {
        members.push(("emutls", crate::EMUTLS_RT));
        "libcompiler_rt.a"
    } else {
        "libc_nonshared.a"
    };
    let mut members = members
        .into_iter()
        .map(|(m, src)| {
            let obj = tc.compile_obj(&target.triple, src, work, m)?;
            Ok((format!("{m}.o"), fs::read(obj)?))
        })
        .collect::<Result<Vec<_>>>()?;
    // FreeBSD ARM uses the same TPIDRURO helper as Linux ARMv6+.
    if os == Bsd::FreeBsd && matches!(target.arch(), "armv6" | "armv7") {
        for (m, asm) in crate::gnu_arch::ARM_NONSHARED {
            let obj = tc.assemble(&target.triple, asm, work, m)?;
            members.push((format!("{m}.o"), fs::read(obj)?));
        }
    }
    crate::ar::write(&out.join(name), &members, crate::ar::Kind::Gnu)
}

/// The unwinder library rustc links: `libgcc_s.so.1` on FreeBSD and NetBSD,
/// with GCC's symbol versions (FreeBSD's is LLVM libunwind with the same
/// ABI). OpenBSD's is `libc++abi.so`, which holds LLVM libunwind's
/// unversioned `_Unwind_*` functions but not `__gcc_personality_v0`.
fn build_unwinder(stubs: Stubs<'_>, os: Bsd) -> Result<()> {
    let target = stubs.target;
    let gcc_s = match target.arch() {
        "armv6" | "armv7" => crate::gnu_arch::GCC_S_ARM,
        _ => crate::target::GCC_S,
    };
    if os == Bsd::OpenBsd {
        let mut s = String::from(".text\n");
        for (n, _) in gcc_s.iter().filter(|(n, _)| n.starts_with("_Unwind_")) {
            elf::function(&mut s, n);
        }
        return stubs.link("cxxabi", &s, "libc++abi.so", None);
    }
    let mut symbols = gcc_s.to_vec();
    if os == Bsd::NetBsd && target.requires_mold() {
        // mold resolves weak references absent from the stub to zero instead
        // of leaving them for ld.elf_so. NetBSD's libgcc-std.ver.in puts
        // both hooks used by crtbegin in GCC_3.0.
        symbols.extend([
            ("__register_frame_info", "GCC_3.0"),
            ("__deregister_frame_info", "GCC_3.0"),
        ]);
    }
    stubs.gcc_stub(&symbols)
}

/// `Scrt1.o`: the OS's `_start` for PIE executables, `environ` and
/// `__progname`, and the ELF note the kernel and ld.so identify the OS by.
/// `crtbeginS.o`: a hidden `__dso_handle`.
fn build_crt(
    tc: &Toolchain,
    target: &Target,
    os: Bsd,
    ptr64: bool,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let (word, size) = if ptr64 { (".quad", 8) } else { (".long", 4) };
    let start = start_asm(target, os)?;
    let (major, minor) = target.bsd_version().unwrap();
    let note = match os {
        // NT_FREEBSD_ABI_TAG with __FreeBSD_version, as crtbrand.S, and
        // NT_FREEBSD_NOINIT_TAG: _start does not run the init arrays,
        // ld-elf.so.1 does.
        Bsd::FreeBsd => format!(
            ".section .note.tag,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"FreeBSD\"\n.long {}\n\
             .long 8, 4, 2\n.asciz \"FreeBSD\"\n.long 0\n",
            u32::from(major) * 100_000 + 500
        ),
        // NetBSD's sysident.S: the OS version and the PaX notes.
        Bsd::NetBsd => format!(
            ".section .note.netbsd.ident,\"a\",%note\n.p2align 2\n.long 7, 4, 1\n.asciz \"NetBSD\"\n.p2align 2\n.long {}\n\
             .section .note.netbsd.pax,\"a\",%note\n.p2align 2\n.long 4, 4, 3\n.asciz \"PaX\"\n.long 0\n",
            u32::from(major) * 100_000_000 + u32::from(minor) * 1_000_000
        ),
        Bsd::DragonFly => unreachable!(),
        // OpenBSD's crt0: the ident note.
        Bsd::OpenBsd => ".section .note.openbsd.ident,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"OpenBSD\"\n.long 0\n"
            .to_string(),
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

/// `_start` for PIE executables, ported from each OS's csu.
fn start_asm(target: &Target, os: Bsd) -> Result<&'static str> {
    Ok(match (os, target.arch()) {
        // FreeBSD lib/csu/amd64/crt1_s.S: _start(char **ap, cleanup).
        (Bsd::FreeBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.align 8
.globl _start
.type _start, @function
_start:
    pushq %rbp
    movq %rsp, %rbp
    movq %rsi, %rcx
    movslq (%rdi), %rax
    leaq 0x8(%rdi), %rsi
    leaq 0x10(%rdi,%rax,8), %rdx
    movl %eax, %edi
    leaq main@plt(%rip), %r8
    callq __libc_start1@plt
    int3
.size _start, . - _start
"#
        }
        // lib/csu/aarch64/crt1_s.S.
        (Bsd::FreeBsd, "aarch64") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mov x3, x2
    add x1, x0, #8
    ldr x0, [x0]
    add x2, x1, x0, lsl #3
    add x2, x2, #8
    adrp x4, :got:main
    ldr x4, [x4, :got_lo12:main]
    bl __libc_start1
.size _start, . - _start
"#
        }
        // lib/csu/i386/crt1_s.S, PIC.
        (Bsd::FreeBsd, "i686" | "i586") => {
            r#"
.att_syntax prefix
.text
.align 4
.globl _start
.type _start, @function
_start:
    popl %esi
    movl %esp, %edi
    xorl %ebp, %ebp
    pushl %ebp
    movl %esp, %ebp
    andl $0xfffffff0, %esp
    subl $12, %esp
    calll 1f
1:  popl %ebx
    addl $_GLOBAL_OFFSET_TABLE_+[.-1b], %ebx
    leal main@GOTOFF(%ebx), %eax
    pushl %eax
    pushl %edx
    movl %edi, %eax
    movl %esi, %ecx
    shll $2, %ecx
    addl %ecx, %eax
    addl $4, %eax
    pushl %eax
    pushl %edi
    pushl %esi
    calll __libc_start1@PLT
    int3
.size _start, . - _start
"#
        }
        // lib/csu/riscv/crt1_s.S and crt1_c.c, with __start's call to
        // __libc_start1 inlined.
        (Bsd::FreeBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mv a3, a2
    addi a1, a0, 8
    ld a0, 0(a0)
    slli t0, a0, 3
    add a2, a1, t0
    addi a2, a2, 8
    .option push
    .option norelax
    lla gp, __global_pointer$
    .option pop
    lla a4, main
    call __libc_start1
.size _start, . - _start
"#
        }
        // FREEBSD_REGISTER_START.
        (Bsd::FreeBsd, "powerpc" | "powerpc64" | "powerpc64le") => "",
        (Bsd::FreeBsd, "armv6" | "armv7") => start::FREEBSD_ARM,
        (Bsd::NetBsd, "armv6" | "armv7") => start::NETBSD_ARM,
        (Bsd::NetBsd, "mipsel") => start::NETBSD_MIPS,
        (Bsd::NetBsd, "powerpc") => start::NETBSD_PPC,
        (Bsd::NetBsd, "sparc64") => start::NETBSD_SPARC64,
        (Bsd::OpenBsd, "powerpc") => start::OPENBSD_PPC,
        (Bsd::OpenBsd, "powerpc64") => start::OPENBSD_PPC64,
        (Bsd::OpenBsd, "sparc64") => start::OPENBSD_SPARC64,
        // NetBSD lib/csu/arch/x86_64/crt0.S: ld.elf_so passes the cleanup
        // function in %rdx and ps_strings in %rbx.
        (Bsd::NetBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.globl _start
.type _start, @function
_start:
    andq $~15, %rsp
    subq $8, %rsp
    movq %rdx, %rdi
    movq %rbx, %rsi
    jmp ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/aarch64/crt0.S: cleanup in x0, ps_strings in x2.
        (Bsd::NetBsd, "aarch64" | "aarch64_be") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mov x1, x2
    b ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/i386/crt0.S: cleanup in %edx, ps_strings in %ebx.
        // Realign the stack for the Rust ___start.
        (Bsd::NetBsd, "i686" | "i586") => {
            r#"
.att_syntax prefix
.text
.globl _start
.type _start, @function
_start:
    andl $-16, %esp
    subl $8, %esp
    pushl %ebx
    pushl %edx
    calll ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/riscv/crt0.S: cleanup in a0, ps_strings in a1.
        (Bsd::NetBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
.option push
.option norelax
    lla gp, __global_pointer$
.option pop
    j ___start
.size _start, . - _start
"#
        }
        // OpenBSD lib/csu/i386/md_init.h: save the initial stack before
        // alignment and pass ld.so's cleanup from %edx as argument four.
        (Bsd::OpenBsd, "i686") => {
            r#"
.att_syntax prefix
.text
.align 4
.globl _start
.type _start, @function
_start:
    movl %esp, %ecx
    andl $-16, %esp
    pushl %edx
    movl (%ecx), %eax
    leal 8(%ecx,%eax,4), %edx
    pushl %edx
    addl $4, %ecx
    pushl %ecx
    pushl %eax
    xorl %ebp, %ebp
    calll ___start
.size _start, . - _start
"#
        }
        // OpenBSD lib/csu/amd64/md_init.h: ld.so passes the cleanup
        // function in %rdx.
        (Bsd::OpenBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.align 8
.globl _start
.type _start, @function
_start:
    endbr64
    movq %rdx, %rcx
    movq (%rsp), %rdi
    leaq 16(%rsp,%rdi,8), %rdx
    leaq 8(%rsp), %rsi
    subq $8, %rsp
    andq $~15, %rsp
    addq $8, %rsp
    jmp ___start
.size _start, . - _start
"#
        }
        // lib/csu/aarch64/md_init.h, cleanup in x2; hint #34 is bti c.
        (Bsd::OpenBsd, "aarch64") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    hint #34
    mov x3, x2
    ldr x0, [sp]
    add x1, sp, #8
    add x2, x1, x0, lsl #3
    add x2, x2, #8
    b ___start
.size _start, . - _start
"#
        }
        // lib/csu/riscv64/md_init.h, cleanup in a3.
        (Bsd::OpenBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    ld a0, 0(sp)
    addi a1, sp, 8
    slli t0, a0, 3
    add a2, a1, t0
    addi a2, a2, 8
    addi sp, sp, -16
    sd zero, 0(sp)
    j ___start
.size _start, . - _start
"#
        }
        (os, a) => bail!("{os:?} on {a} is not supported yet"),
    })
}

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

#[cfg(test)]
#[path = "../unit_tests/freebsd.rs"]
mod freebsd_cabi;

#[cfg(test)]
#[path = "../unit_tests/netbsd.rs"]
mod netbsd_cabi;

#[cfg(test)]
#[path = "../unit_tests/openbsd.rs"]
mod openbsd_cabi;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_latest_supported_snapshot_not_newer_than_target() -> Result<()> {
        for (spec, expected) in [
            ("x86_64-unknown-freebsd.14.3", [14, 0, 0]),
            ("x86_64-unknown-freebsd.16", [15, 0, 0]),
            ("x86_64-unknown-netbsd.10.5", [10, 1, 0]),
            ("riscv64gc-unknown-netbsd", [11, 0, 0]),
            ("i586-unknown-netbsd.11.2", [11, 1, 0]),
            ("x86_64-unknown-openbsd.8.1", [8, 0, 0]),
        ] {
            let target = Target::parse(spec)?;
            assert_eq!(select(&target, target.bsd().unwrap())?.2, expected);
        }
        for spec in [
            "x86_64-unknown-freebsd.13",
            "x86_64-unknown-netbsd.10",
            "x86_64-unknown-openbsd.7.7",
        ] {
            assert!(check_target(&Target::parse(spec)?).is_err());
        }
        Ok(())
    }

    fn libc_asm(spec: &str) -> String {
        let t = Target::parse(spec).unwrap();
        let os = t.bsd().unwrap();
        let (header, key, release) = select(&t, os).unwrap();
        let db = header.inflate().unwrap();
        let mut snapshot = db.snapshot(&key, release).unwrap();
        stub(os, "c", snapshot.remove("c").unwrap(), t.is_64_bit()).0
    }

    #[test]
    fn freebsd_release_picks_symbol_versions() {
        // FreeBSD 12 changed stat for 64-bit inodes: FBSD_1.5 is the
        // default from then on, and FBSD_1.0's stays as a compat symbol.
        let asm = libc_asm("x86_64-unknown-freebsd.14");
        assert!(asm.contains("stat@@FBSD_1.5"));
        assert!(asm.contains("stat@FBSD_1.0,"));
        // FreeBSD 14 is FBSD_1.7: nothing from 15's FBSD_1.8.
        assert!(!asm.contains("FBSD_1.8"));
        assert!(libc_asm("x86_64-unknown-freebsd.15").contains("FBSD_1.8"));
    }

    #[test]
    fn freebsd_private_syscalls() {
        for release in [14, 15] {
            let asm = libc_asm(&format!("x86_64-unknown-freebsd.{release}"));
            assert!(asm.contains("__sys_writev@@FBSDprivate_1.0"));
            assert!(asm.contains("__sys_fsync@@FBSDprivate_1.0"));
            assert_eq!(asm.matches("FBSDprivate").count(), 2);
            assert!(asm.contains(".quad __progname") && asm.contains(".quad environ"));
        }
    }

    #[test]
    fn openbsd_libc_follows_releases() {
        let old = libc_asm("x86_64-unknown-openbsd.7.9");
        assert!(old.contains(".weak SHA256Transform\n") && !old.contains("getexecpath"));
        let new = libc_asm("x86_64-unknown-openbsd");
        assert!(new.contains(".weak getexecpath\n") && !new.contains("SHA256Transform"));
    }

    #[test]
    fn netbsd_exports_unversioned() {
        for spec in ["x86_64-unknown-netbsd", "sparc64-unknown-netbsd"] {
            let asm = libc_asm(spec);
            assert!(asm.contains(".globl malloc\n") && !asm.contains(".symver"));
        }
        let openbsd = libc_asm("sparc64-unknown-openbsd");
        assert!(openbsd.contains(".weak getexecpath\n") && !openbsd.contains(".symver"));
    }
}
