//! Per-architecture glibc facts, startup code, and `libgcc_s` unwinder tables.

use anyhow::{Context, Result};

use crate::target::GlibcVersion;

/// Facts about a glibc architecture. The `_start` code is a port of glibc's
/// `sysdeps/<arch>/start.S`; `INIT_LOAD`/`INIT_LIT` are replaced depending on
/// whether `__libc_start_main` still takes an init callback (glibc < 2.34).
pub(crate) struct GnuArch {
    /// Rust target triples that map to this entry.
    pub rust: &'static [&'static str],
    /// Target key in the GNU CABI snapshot.
    pub abilists: &'static str,
    pub ldso: &'static str,
    pub ptr64: bool,
    pub stat_ver: i32,
    pub mknod_ver: i32,
    pub start: &'static str,
    /// `(init present, init absent)` replacements for `INIT_LOAD` and `INIT_LIT`.
    pub init_load: (&'static str, &'static str),
    pub init_lit: (&'static str, &'static str),
    pub gcc_s: &'static [(&'static str, &'static str)],
    /// Extra assembly for `libc_nonshared.a` (helpers libgcc.a would provide).
    pub nonshared_asm: &'static [(&'static str, &'static str)],
    /// The oldest glibc Rust's standard library supports on this arch.
    pub min_glibc: GlibcVersion,
}

const X86_64_START: &str = r#"
.att_syntax prefix
.text
.globl _start
.type _start,%function
_start:
    xor %ebp, %ebp
    mov %rdx, %r9
    pop %rsi
    mov %rsp, %rdx
    and $-16, %rsp
    push %rax
    push %rsp
    xor %r8d, %r8d
    INIT_LOAD
    mov main@GOTPCREL(%rip), %rdi
    call *__libc_start_main@GOTPCREL(%rip)
    hlt
"#;

const AARCH64_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
    mov x29, #0
    mov x30, #0
    mov x5, x0
    ldr x1, [sp]
    add x2, sp, #8
    mov x6, sp
    adrp x0, :got:main
    ldr x0, [x0, :got_lo12:main]
    INIT_LOAD
    mov x4, #0
    bl __libc_start_main
    bl abort
"#;

// PC-relative literals only: absolute ones fail PIE links with R_ARM_ABS32.
const ARM_START: &str = r#"
.text
.syntax unified
.arm
.globl _start
.type _start,%function
_start:
    mov fp, #0
    mov lr, #0
    pop {a2}
    mov a3, sp
    push {a3}
    push {a1}
    INIT_LOAD
    ldr a1, .Lmain
.Lp2: add a1, pc, a1
    bl __libc_start_main
    bl abort
INIT_LIT
.Lmain: .word main - (.Lp2 + 8)
"#;

// i386: the PIC (Scrt1.o) variant, which finds the GOT through %ebx.
const I686_START: &str = r#"
.att_syntax prefix
.text
.globl _start
.type _start,%function
_start:
    xorl %ebp, %ebp
    popl %esi
    movl %esp, %ecx
    andl $0xfffffff0, %esp
    pushl %eax
    pushl %esp
    pushl %edx
    call .Lget_pc
    addl $_GLOBAL_OFFSET_TABLE_, %ebx
    pushl $0
    INIT_LOAD
    pushl %ecx
    pushl %esi
    pushl main@GOT(%ebx)
    call __libc_start_main@PLT
    hlt
.Lget_pc:
    movl (%esp), %ebx
    ret
.section .rodata
.globl _fp_hw
.type _fp_hw,%object
.size _fp_hw, 4
_fp_hw: .long 3
"#;

// Both PowerPC64 ABIs pass { sda_base, main, init, fini } to libc. ELFv1
// loads the TOC from the function descriptor; ELFv2 derives it from r12.
macro_rules! ppc64_start {
    ($entry:literal) => {
        concat!(
            r#"
.section .data.rel.ro.local,"aw"
.balign 8
.Lstart_addresses:
    .quad 0
    .quad main
    INIT_LIT
    .quad 0
"#,
            $entry,
            r#"
    mr 9, 1
    clrrdi 1, 1, 4
    li 0, 0
    stdu 1, -128(1)
    mtlr 0
    std 0, 0(1)
    addis 8, 2, .Lstart_addresses@toc@ha
    addi 8, 8, .Lstart_addresses@toc@l
    b __libc_start_main
    nop
"#
        )
    };
}

const PPC64_START: &str = ppc64_start!(
    r#"
.section .opd,"aw"
.balign 8
.globl _start
.type _start,%function
_start:
    .quad .Lentry, .TOC.@tocbase, 0
.text
.Lentry:
"#
);

const PPC64_ELFV2_START: &str = ppc64_start!(
    r#"
.text
.globl _start
.type _start,%function
_start:
0:  addis 2, 12, .TOC.-0b@ha
    addi 2, 2, .TOC.-0b@l
    .localentry _start, .-_start
"#
);

// SPARC V9: %sp has a 2047-byte bias. After reserving six argument slots,
// argc follows the 176-byte frame. Preserve the loader's finalizer in %g1.
const SPARC64_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
    sethi %hi(_GLOBAL_OFFSET_TABLE_-4), %l7
    call 1f
    or %l7, %lo(_GLOBAL_OFFSET_TABLE_+4), %l7
1:  add %l7, %o7, %l7
    clr %fp
    sub %sp, 48, %sp
    ldx [%sp+2223], %o1
    add %sp, 2231, %o2
    sethi %hi(main), %o0
    or %o0, %lo(main), %o0
    ldx [%l7+%o0], %o0
    INIT_LOAD
    clr %o4
    mov %g1, %o5
    stx %sp, [%sp+2223]
    call __libc_start_main
    nop
    unimp 0
"#;

// 32-bit SPARC (V8+): no stack bias; after subtracting the 104-byte frame,
// argc follows the 64-byte register window save area at [%sp+168].
const SPARC_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
    sethi %hi(_GLOBAL_OFFSET_TABLE_-4), %l7
    call 1f
    or %l7, %lo(_GLOBAL_OFFSET_TABLE_+4), %l7
1:  add %l7, %o7, %l7
    clr %fp
    sub %sp, 104, %sp
    ld [%sp+168], %o1
    add %sp, 172, %o2
    sethi %hi(main), %o0
    or %o0, %lo(main), %o0
    ld [%l7+%o0], %o0
    INIT_LOAD
    clr %o4
    mov %g1, %o5
    st %sp, [%sp+92]
    call __libc_start_main
    nop
    unimp 0
"#;

// powerpc: __libc_start_main takes the same structure as on powerpc64le.
// rust-lld's PLT stubs in position-independent code load through r30, so
// point it at the GOT as glibc does. r13 gets the unused small data base.
const PPC_START: &str = r#"
.section .data.rel.ro.local,"aw"
.balign 4
.Lstart_addresses:
    .long 0
    .long main
    INIT_LIT
    .long 0
.text
.globl _start
.type _start,%function
_start:
    mr 9, 1
    clrrwi 1, 1, 4
    bcl 20, 31, .Lgot
.Lgot:
    mflr 13
    li 0, 0
    stwu 1, -16(1)
    mtlr 0
    stw 0, 0(1)
    addis 30, 13, _GLOBAL_OFFSET_TABLE_-.Lgot@ha
    addis 8, 13, .Lstart_addresses-.Lgot@ha
    addi 30, 30, _GLOBAL_OFFSET_TABLE_-.Lgot@l
    lwzu 13, .Lstart_addresses-.Lgot@l(8)
    b __libc_start_main@plt
"#;

const S390X_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
    la %r4, 8(%r15)
    lg %r3, 0(%r15)
    lghi %r0, -16
    ngr %r15, %r0
    aghi %r15, -176
    xc 0(8,%r15), 0(%r15)
    stmg %r14, %r15, 160(%r15)
    la %r7, 160(%r15)
    lghi %r6, 0
    INIT_LOAD
    larl %r2, main@GOTENT
    lg %r2, 0(%r2)
    brasl %r14, __libc_start_main@plt
    .word 0
"#;

// lld does not relax against gp unless asked, but set it as glibc does.
const RISCV64_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
.option push
.option norelax
    lla gp, __global_pointer$
.option pop
    mv a5, a0
.Lmain:
    auipc a0, %got_pcrel_hi(main)
    ld a0, %pcrel_lo(.Lmain)(a0)
    ld a1, 0(sp)
    addi a2, sp, 8
    andi sp, sp, -16
    INIT_LOAD
    li a4, 0
    mv a6, sp
    call __libc_start_main@plt
    ebreak
"#;

const LOONGARCH64_START: &str = r#"
.text
.globl _start
.type _start,%function
_start:
    or $a5, $a0, $zero
    la.got $a0, main
    ld.d $a1, $sp, 0
    addi.d $a2, $sp, 8
    bstrins.d $sp, $zero, 3, 0
    move $a3, $zero
    move $a4, $zero
    or $a6, $sp, $zero
    bl __libc_start_main
    bl abort
"#;

// libgcc_s unwinder ABI, checked against real libgcc_s.so.1 files (CentOS 7
// x86_64 gcc 4.8.5; Debian arm64, i386, powerpc, ppc64el, s390x, riscv64,
// loong64).
pub(crate) const GCC_S: &[(&str, &str)] = &[
    ("_Unwind_Backtrace", "GCC_3.3"),
    ("_Unwind_DeleteException", "GCC_3.0"),
    ("_Unwind_FindEnclosingFunction", "GCC_3.3"),
    ("_Unwind_Find_FDE", "GCC_3.0"),
    ("_Unwind_ForcedUnwind", "GCC_3.0"),
    ("_Unwind_GetCFA", "GCC_3.3"),
    ("_Unwind_GetDataRelBase", "GCC_3.0"),
    ("_Unwind_GetGR", "GCC_3.0"),
    ("_Unwind_GetIP", "GCC_3.0"),
    ("_Unwind_GetIPInfo", "GCC_4.2.0"),
    ("_Unwind_GetLanguageSpecificData", "GCC_3.0"),
    ("_Unwind_GetRegionStart", "GCC_3.0"),
    ("_Unwind_GetTextRelBase", "GCC_3.0"),
    ("_Unwind_RaiseException", "GCC_3.0"),
    ("_Unwind_Resume", "GCC_3.0"),
    ("_Unwind_Resume_or_Rethrow", "GCC_3.3"),
    ("_Unwind_SetGR", "GCC_3.0"),
    ("_Unwind_SetIP", "GCC_3.0"),
    ("__gcc_personality_v0", "GCC_3.3.1"),
];

// ARM EHABI: most symbols are GCC_3.0, the EHABI-specific ones GCC_3.5.
pub(crate) const GCC_S_ARM: &[(&str, &str)] = &[
    ("_Unwind_Backtrace", "GCC_4.3.0"),
    ("_Unwind_Complete", "GCC_3.5"),
    ("_Unwind_DeleteException", "GCC_3.0"),
    ("_Unwind_ForcedUnwind", "GCC_3.0"),
    ("_Unwind_GetCFA", "GCC_3.3"),
    ("_Unwind_GetDataRelBase", "GCC_3.0"),
    ("_Unwind_GetLanguageSpecificData", "GCC_3.0"),
    ("_Unwind_GetRegionStart", "GCC_3.0"),
    ("_Unwind_GetTextRelBase", "GCC_3.0"),
    ("_Unwind_RaiseException", "GCC_3.0"),
    ("_Unwind_Resume", "GCC_3.0"),
    ("_Unwind_Resume_or_Rethrow", "GCC_3.3"),
    ("_Unwind_VRS_Get", "GCC_3.5"),
    ("_Unwind_VRS_Pop", "GCC_3.5"),
    ("_Unwind_VRS_Set", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr0", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr1", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr2", "GCC_3.5"),
    ("__gnu_unwind_frame", "GCC_3.5"),
    ("__gcc_personality_v0", "GCC_3.3.1"),
];

// __aeabi_read_tp normally comes from libgcc.a; compiler_builtins lacks it.
// `.arm` because Thumb targets otherwise assemble Thumb code under a symbol
// marked as ARM, which callers enter in the wrong state.
pub(crate) const ARM_NONSHARED: &[(&str, &str)] = &[(
    "__aeabi_read_tp",
    ".arm\n.text\n.globl __aeabi_read_tp\n.hidden __aeabi_read_tp\n.type __aeabi_read_tp,%function\n__aeabi_read_tp:\n    mrc p15, 0, r0, c13, c0, 3\n    bx lr\n",
)];

// ARMv4T and ARMv5TE have no TPIDRURO; ask the kernel helper at 0xffff0fe0.
const ARM_LEGACY_NONSHARED: &[(&str, &str)] = &[(
    "__aeabi_read_tp",
    ".text\n.globl __aeabi_read_tp\n.hidden __aeabi_read_tp\n.type __aeabi_read_tp,%function\n__aeabi_read_tp:\n    mvn r0, #0xf000\n    sub pc, r0, #31\n",
)];

const ARM_INIT_LOAD: (&str, &str) = (
    "ldr ip, .Linit\n.Lp1: add ip, pc, ip\n    mov a4, #0\n    push {a4}\n    mov a4, ip",
    "mov a4, #0\n    push {a4}",
);
const ARM_INIT_LIT: (&str, &str) = (".Linit: .word __libc_csu_init - (.Lp1 + 8)", "");

// Both RISC-V profiles use LP64D, but Rust sets different glibc floors.
const RISCV64GC: GnuArch = GnuArch {
    rust: &["riscv64gc-unknown-linux-gnu"],
    abilists: "riscv64-linux-gnu",
    ldso: "/lib/ld-linux-riscv64-lp64d.so.1",
    ptr64: true,
    stat_ver: 0,
    mknod_ver: 0,
    start: RISCV64_START,
    init_load: ("lla a3, __libc_csu_init", "li a3, 0"),
    init_lit: ("", ""),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 29, 0),
};

// At process entry $25 is unspecified. Recover the GOT from a local
// branch-and-link, preserving the loader's finalizer in $2.
const MIPS: GnuArch = GnuArch {
    rust: &["mips-unknown-linux-gnu"],
    abilists: "mips-linux-gnueabihf",
    ldso: "/lib/ld.so.1",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    start: r#"
.text
.set noreorder
.globl __start
.globl _start
__start:
_start:
    bal 1f
    nop
1:  .cpload $31
    lw $4, %got(main)($gp)
    lw $5, 0($sp)
    addiu $6, $sp, 4
    INIT_LOAD
    addiu $sp, $sp, -32
    sw $zero, 16($sp)
    sw $2, 20($sp)
    sw $sp, 24($sp)
    lw $25, %call16(__libc_start_main)($gp)
    jalr $25
    nop
    break
"#,
    init_load: ("lw $7, %got(__libc_csu_init)($gp)", "move $7, $zero"),
    init_lit: ("", ""),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};
const MIPS64: GnuArch = GnuArch {
    rust: &["mips64-unknown-linux-gnuabi64"],
    abilists: "mips64-linux-gnuabi64",
    ldso: "/lib64/ld.so.1",
    ptr64: true,
    start: r#"
.text
.set noreorder
.globl __start
.globl _start
__start:
_start:
    bal 1f
    nop
1:  lui $gp, %hi(%neg(%gp_rel(1b)))
    daddu $gp, $gp, $31
    daddiu $gp, $gp, %lo(%neg(%gp_rel(1b)))
    ld $4, %got_disp(main)($gp)
    ld $5, 0($sp)
    daddiu $6, $sp, 8
    INIT_LOAD
    move $8, $zero
    move $9, $2
    move $10, $sp
    ld $25, %call16(__libc_start_main)($gp)
    jalr $25
    nop
    break
"#,
    init_load: ("ld $7, %got_disp(__libc_csu_init)($gp)", "move $7, $zero"),
    ..MIPS
};
const MIPS_R6: GnuArch = GnuArch {
    rust: &["mipsisa32r6-unknown-linux-gnu"],
    ldso: "/lib/ld-linux-mipsn8.so.1",
    min_glibc: GlibcVersion::new(2, 23, 0),
    ..MIPS
};
const MIPS64_R6: GnuArch = GnuArch {
    rust: &["mipsisa64r6-unknown-linux-gnuabi64"],
    ldso: "/lib64/ld-linux-mipsn8.so.1",
    min_glibc: GlibcVersion::new(2, 23, 0),
    ..MIPS64
};
pub(crate) const X86_64: GnuArch = GnuArch {
    rust: &[
        "x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnuasan",
        "x86_64-unknown-linux-gnumsan",
        "x86_64-unknown-linux-gnutsan",
    ],
    abilists: "x86_64-linux-gnu",
    ldso: "/lib64/ld-linux-x86-64.so.2",
    ptr64: true,
    stat_ver: 1,
    mknod_ver: 0,
    start: X86_64_START,
    init_load: ("lea __libc_csu_init(%rip), %rcx", "xor %ecx, %ecx"),
    init_lit: ("", ""),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};
const AARCH64: GnuArch = GnuArch {
    rust: &["aarch64-unknown-linux-gnu"],
    abilists: "aarch64-linux-gnu",
    ldso: "/lib/ld-linux-aarch64.so.1",
    ptr64: true,
    stat_ver: 0,
    mknod_ver: 0,
    start: AARCH64_START,
    init_load: (
        "adrp x3, __libc_csu_init\n    add x3, x3, :lo12:__libc_csu_init",
        "mov x3, #0",
    ),
    init_lit: ("", ""),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const PPC64: GnuArch = GnuArch {
    rust: &["powerpc64-unknown-linux-gnu"],
    abilists: "powerpc64-linux-gnu",
    ldso: "/lib64/ld64.so.1",
    ptr64: true,
    stat_ver: 1,
    mknod_ver: 1,
    start: PPC64_START,
    init_load: ("", ""),
    init_lit: (".quad __libc_csu_init", ".quad 0"),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const ARM_EABI: GnuArch = GnuArch {
    rust: &["armv7-unknown-linux-gnueabi", "arm-unknown-linux-gnueabi"],
    abilists: "arm-linux-gnueabi",
    ldso: "/lib/ld-linux.so.3",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    start: ARM_START,
    init_load: ARM_INIT_LOAD,
    init_lit: ARM_INIT_LIT,
    gcc_s: GCC_S_ARM,
    nonshared_asm: ARM_NONSHARED,
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const I686: GnuArch = GnuArch {
    rust: &["i686-unknown-linux-gnu", "i586-unknown-linux-gnu"],
    abilists: "x86-linux-gnu",
    ldso: "/lib/ld-linux.so.2",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    start: I686_START,
    init_load: (
        "leal __libc_csu_init@GOTOFF(%ebx), %eax\n    pushl %eax",
        "pushl $0",
    ),
    init_lit: ("", ""),
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

pub(crate) const GNU_ARCHES: &[GnuArch] = &[
    X86_64,
    GnuArch {
        rust: &["x86_64-unknown-hurd-gnu"],
        abilists: "x86_64-hurd-gnu",
        ldso: "/lib/ld-x86-64.so.1",
        min_glibc: GlibcVersion::new(2, 41, 0),
        ..X86_64
    },
    GnuArch {
        rust: &["i686-unknown-hurd-gnu"],
        abilists: "i686-hurd-gnu",
        ldso: "/lib/ld.so",
        min_glibc: GlibcVersion::new(2, 41, 0),
        ..I686
    },
    GnuArch {
        rust: &["x86_64-unknown-linux-gnux32"],
        abilists: "x86_64-linux-gnux32",
        ldso: "/libx32/ld-linux-x32.so.2",
        ptr64: false,
        start: r#"
.att_syntax prefix
.text
.globl _start
_start:
    xor %ebp, %ebp
    mov %edx, %r9d
    mov (%rsp), %esi
    lea 4(%rsp), %edx
    and $-16, %rsp
    push %rax
    push %rsp
    xor %r8d, %r8d
    INIT_LOAD
    mov main@GOTPCREL(%rip), %edi
    call *__libc_start_main@GOTPCREL(%rip)
    hlt
"#,
        ..X86_64
    },
    AARCH64,
    GnuArch {
        rust: &["aarch64_be-unknown-linux-gnu"],
        abilists: "aarch64_be-linux-gnu",
        ldso: "/lib/ld-linux-aarch64_be.so.1",
        ..AARCH64
    },
    MIPS,
    GnuArch {
        rust: &["mipsel-unknown-linux-gnu"],
        abilists: "mipsel-linux-gnueabihf",
        ..MIPS
    },
    MIPS64,
    GnuArch {
        rust: &["mips64el-unknown-linux-gnuabi64"],
        abilists: "mips64el-linux-gnuabi64",
        ..MIPS64
    },
    MIPS_R6,
    GnuArch {
        rust: &["mipsisa32r6el-unknown-linux-gnu"],
        abilists: "mipsel-linux-gnueabihf",
        ..MIPS_R6
    },
    MIPS64_R6,
    GnuArch {
        rust: &["mipsisa64r6el-unknown-linux-gnuabi64"],
        abilists: "mips64el-linux-gnuabi64",
        ..MIPS64_R6
    },
    GnuArch {
        rust: &["riscv32gc-unknown-linux-gnu"],
        abilists: "riscv32-linux-gnu",
        ldso: "/lib/ld-linux-riscv32-ilp32d.so.1",
        ptr64: false,
        min_glibc: GlibcVersion::new(2, 33, 0),
        start: r#"
.text
.globl _start
_start:
.option push
.option norelax
    lla gp, __global_pointer$
.option pop
    mv a5, a0
    lga a0, main
    lw a1, 0(sp)
    addi a2, sp, 4
    andi sp, sp, -16
    INIT_LOAD
    li a4, 0
    mv a6, sp
    call __libc_start_main@plt
    ebreak
"#,
        ..RISCV64GC
    },
    GnuArch {
        rust: &[
            "armv7-unknown-linux-gnueabihf",
            "arm-unknown-linux-gnueabihf",
            "thumbv7neon-unknown-linux-gnueabihf",
        ],
        abilists: "arm-linux-gnueabihf",
        ldso: "/lib/ld-linux-armhf.so.3",
        ..ARM_EABI
    },
    ARM_EABI,
    GnuArch {
        rust: &["armeb-unknown-linux-gnueabi"],
        abilists: "armeb-linux-gnueabi",
        ..ARM_EABI
    },
    GnuArch {
        rust: &[
            "armv4t-unknown-linux-gnueabi",
            "armv5te-unknown-linux-gnueabi",
        ],
        nonshared_asm: ARM_LEGACY_NONSHARED,
        ..ARM_EABI
    },
    I686,
    GnuArch {
        rust: &["powerpc-unknown-linux-gnu"],
        abilists: "powerpc-linux-gnueabihf",
        ldso: "/lib/ld.so.1",
        ptr64: false,
        stat_ver: 3,
        mknod_ver: 1,
        start: PPC_START,
        init_load: ("", ""),
        init_lit: (".long __libc_csu_init", ".long 0"),
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    PPC64,
    GnuArch {
        // glibc's ELFv2 symbol versions start at 2.17 on both endiannesses.
        rust: &[
            "powerpc64le-unknown-linux-gnu",
            "powerpc64-unknown-linux-gnuelfv2",
        ],
        abilists: "powerpc64le-linux-gnu",
        ldso: "/lib64/ld64.so.2",
        start: PPC64_ELFV2_START,
        ..PPC64
    },
    GnuArch {
        rust: &["sparc-unknown-linux-gnu"],
        abilists: "sparc-linux-gnu",
        ldso: "/lib/ld-linux.so.2",
        ptr64: false,
        stat_ver: 3,
        mknod_ver: 1,
        start: SPARC_START,
        init_load: (
            "sethi %hi(__libc_csu_init), %o3\n    or %o3, %lo(__libc_csu_init), %o3\n    ld [%l7+%o3], %o3",
            "clr %o3",
        ),
        init_lit: ("", ""),
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    GnuArch {
        rust: &["sparc64-unknown-linux-gnu"],
        abilists: "sparc64-linux-gnu",
        ldso: "/lib64/ld-linux.so.2",
        ptr64: true,
        stat_ver: 1,
        mknod_ver: 1,
        start: SPARC64_START,
        init_load: (
            "sethi %hi(__libc_csu_init), %o3\n    or %o3, %lo(__libc_csu_init), %o3\n    ldx [%l7+%o3], %o3",
            "clr %o3",
        ),
        init_lit: ("", ""),
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    GnuArch {
        rust: &["s390x-unknown-linux-gnu"],
        abilists: "s390x-linux-gnu",
        ldso: "/lib/ld64.so.1",
        ptr64: true,
        stat_ver: 1,
        mknod_ver: 0,
        start: S390X_START,
        init_load: ("larl %r5, __libc_csu_init", "lghi %r5, 0"),
        init_lit: ("", ""),
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    RISCV64GC,
    GnuArch {
        rust: &["riscv64a23-unknown-linux-gnu"],
        min_glibc: GlibcVersion::new(2, 39, 0),
        ..RISCV64GC
    },
    GnuArch {
        rust: &["loongarch64-unknown-linux-gnu"],
        abilists: "loongarch64-linux-gnu",
        ldso: "/lib64/ld-linux-loongarch-lp64d.so.1",
        ptr64: true,
        stat_ver: 0,
        mknod_ver: 0,
        start: LOONGARCH64_START,
        init_load: ("", ""),
        init_lit: ("", ""),
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 36, 0),
    },
];

// Keep the vendor target for rustc, but use the matching Linux ABI for
// glibc data, Clang and the supplemental compiler-rt source list.
pub(crate) const VENDOR_TARGETS: &[(&str, &str)] = &[
    ("aarch64-oe-linux-gnu", "aarch64-unknown-linux-gnu"),
    ("armv7-oe-linux-gnueabihf", "armv7-unknown-linux-gnueabihf"),
    ("i686-oe-linux-gnu", "i686-unknown-linux-gnu"),
    ("powerpc64-oe-linux-gnu", "powerpc64-unknown-linux-gnu"),
    ("powerpc64le-oe-linux-gnu", "powerpc64le-unknown-linux-gnu"),
    ("riscv64-oe-linux-gnu", "riscv64gc-unknown-linux-gnu"),
    ("x86_64-oe-linux-gnu", "x86_64-unknown-linux-gnu"),
    ("aarch64-vega-linux-gnu", "aarch64-unknown-linux-gnu"),
    (
        "armv7-vega-linux-gnueabihf",
        "armv7-unknown-linux-gnueabihf",
    ),
    ("x86_64-vega-linux-gnu", "x86_64-unknown-linux-gnu"),
];

pub(crate) fn linux_abi(triple: &str) -> &str {
    VENDOR_TARGETS
        .iter()
        .find_map(|&(vendor, abi)| (vendor == triple).then_some(abi))
        .unwrap_or(triple)
}

impl GnuArch {
    pub(crate) fn floor(&self, triple: &str) -> GlibcVersion {
        if triple.contains("-vega-") {
            GlibcVersion::new(2, 35, 0)
        } else {
            self.min_glibc
        }
    }
}

pub(crate) fn gnu_arch(triple: &str) -> Result<&'static GnuArch> {
    let abi = linux_abi(triple);
    GNU_ARCHES
        .iter()
        .find(|a| a.rust.contains(&abi))
        .with_context(|| {
            let known: Vec<_> = GNU_ARCHES
                .iter()
                .flat_map(|a| a.rust.iter().copied())
                .chain(VENDOR_TARGETS.iter().map(|t| t.0))
                .collect();
            format!(
                "glibc target `{triple}` is not supported yet (supported: {})",
                known.join(", ")
            )
        })
}
