//! Translate each dynamic loader's entry registers to the C startup ABI.

// FreeBSD lib/csu/arm/crt1_s.S: save cleanup and ps_strings in the two
// stack arguments of the PowerPC-style __start before consuming argc.
pub(super) const FREEBSD_ARM: &str = r#"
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
pub(super) const NETBSD_ARM: &str = r#"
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

pub(super) const NETBSD_MIPS: &str = r#"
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

pub(super) const NETBSD_PPC: &str = r#"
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
pub(super) const OPENBSD_PPC: &str = r#"
.text
.globl _start
.type _start, @function
_start:
    mr 6, 7
    b ___start
.size _start, . - _start
"#;

pub(super) const OPENBSD_PPC64: &str = r#"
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
pub(super) const NETBSD_SPARC64: &str = r#"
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
pub(super) const OPENBSD_SPARC64: &str = r#"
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
