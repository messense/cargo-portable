//! Translate each dynamic loader's entry registers to the C startup ABI.

use anyhow::{Result, bail};

use crate::target::{Bsd, Target};

// FreeBSD lib/csu/arm/crt1_s.S: save cleanup and ps_strings in the two
// stack arguments of the PowerPC-style __start before consuming argc.
const FREEBSD_ARM: &str = r#"
.syntax unified
.arm
.text
.globl _start
.type _start, %function
_start:
    mov r3, r1
    mov r4, r0
    ldr r0, [sp]
    add r1, sp, #4
    bic sp, sp, #7
    push {r2, r4}
    add r2, r1, r0, lsl #2
    add r2, r2, #4
    b __start
.size _start, . - _start
"#;

// NetBSD lib/csu/arch/*/crt0.S: ___start(cleanup, ps_strings).
const NETBSD_ARM: &str = r#"
.syntax unified
.arm
.text
.globl _start
.type _start, %function
_start:
    mov r1, r0
    mov r0, r2
    bic sp, sp, #7
    b ___start
.size _start, . - _start
"#;

const NETBSD_MIPS: &str = r#"
.text
.globl __start
.globl _start
.type _start, @function
__start:
_start:
    .set noreorder
    .cpload $25
    move $4, $5
    lw $25, %call16(___start)($28)
    jr $25
    move $5, $7
    .set reorder
.size _start, . - _start
"#;

const NETBSD_PPC: &str = r#"
.text
.globl _start
.type _start, @function
_start:
    mr 3, 7
    mr 4, 8
    b ___start
.size _start, . - _start
"#;

// OpenBSD lib/csu/*/md_init.h: ___start(argc, argv, envp, cleanup).
const OPENBSD_PPC: &str = r#"
.text
.globl _start
.type _start, @function
_start:
    mr 6, 7
    b ___start
.size _start, . - _start
"#;

const OPENBSD_PPC64: &str = r#"
.text
.globl _start
.type _start, @function
_start:
    bl 1f
1:  mflr 12
    addis 2, 12, .TOC.-1b@ha
    addi 2, 2, .TOC.-1b@l
    mr 6, 7
    li 7, 0
    stdu 7, -64(1)
    b ___start
.size _start, . - _start
"#;

// NetBSD lib/csu/arch/sparc64/crt0.S: cleanup in %g3, ps_strings in %g1.
const NETBSD_SPARC64: &str = r#"
.text
.align 4
.register %g2,#scratch
.register %g3,#scratch
.globl _start
.globl __start
.type _start, %function
_start:
__start:
    clr %fp
    clr %g4
    mov %g3, %o0
    ba,pt %icc, ___start
    mov %g1, %o1
.size _start, . - _start
"#;

// OpenBSD lib/csu/sparc64/md_init.h: %sp + 2175 points to argc, argv, envp;
// ld.so passes cleanup in %g1.
const OPENBSD_SPARC64: &str = r#"
.text
.align 4
.globl _start
.globl __start
.type _start, %function
_start:
__start:
    clr %fp
    add %sp, 2175, %o4
    ldx [%o4], %o0
    add %o4, 8, %o1
    sllx %o0, 3, %o2
    add %o2, %o1, %o2
    add %o2, 8, %o2
    ba,pt %icc, ___start
    mov %g1, %o3
.size _start, . - _start
"#;

/// `_start` for PIE executables, ported from each OS's csu.
pub(super) fn start_asm(target: &Target, os: Bsd) -> Result<&'static str> {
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
        (Bsd::FreeBsd, "armv6" | "armv7") => FREEBSD_ARM,
        (Bsd::NetBsd, "armv6" | "armv7") => NETBSD_ARM,
        (Bsd::NetBsd, "mipsel") => NETBSD_MIPS,
        (Bsd::NetBsd, "powerpc") => NETBSD_PPC,
        (Bsd::NetBsd, "sparc64") => NETBSD_SPARC64,
        (Bsd::OpenBsd, "powerpc") => OPENBSD_PPC,
        (Bsd::OpenBsd, "powerpc64") => OPENBSD_PPC64,
        (Bsd::OpenBsd, "sparc64") => OPENBSD_SPARC64,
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
