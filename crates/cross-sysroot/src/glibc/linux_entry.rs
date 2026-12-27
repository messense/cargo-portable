// Compiled as a separate target object by Toolchain::compile_obj.
#![no_std]

use core::arch::global_asm;

// glibc checks this executable marker on ABIs that had an older FILE layout.
#[no_mangle]
pub static _IO_stdin_used: u32 = 0x20001;

#[cfg(target_arch = "x86")]
#[no_mangle]
pub static _fp_hw: u32 = 3;

// Preserve the ABI note on ports that historically provided one.
#[cfg(not(any(
    target_arch = "arm",
    all(target_arch = "aarch64", target_endian = "little"),
    all(
        target_arch = "x86_64",
        target_os = "linux",
        target_pointer_width = "64"
    ),
)))]
global_asm!(r#".pushsection .note.ABI-tag,"a",%note
    .balign 4
    .long 4, 16, 1
    .asciz "GNU"
    .if {hurd}
    .long 1, 0, 0, 0
    .else
    .long 0, 3, 2, 0
    .endif
    .popsection"#, hurd = const cfg!(target_os = "hurd") as usize);

#[cfg(target_arch = "x86")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    .cfi_startproc
    .cfi_undefined eip
    mov eax, esp
    and esp, -16
    sub esp, 8
    push edx
    push eax
    xor ebp, ebp
    call {enter}
    ud2
    .cfi_endproc
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

// Save the argument vector before aligning the call stack. Invoking the
// x86-64 glibc 2.28 loader explicitly can leave rsp eight bytes off.
#[cfg(target_arch = "x86_64")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    .cfi_startproc
    .cfi_undefined rip
    mov rdi, rsp
    mov rsi, rdx
    xor ebp, ebp
    and rsp, -16
    call {enter}
    ud2
    .cfi_endproc
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

#[cfg(target_arch = "aarch64")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    .cfi_startproc
    .cfi_undefined x30
    mov x1, x0
    mov x0, sp
    mov x29, xzr
    bl {enter}
    brk #0
    .cfi_endproc
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

// The interpreter hands us its finalizer in r0. Preserve the original stack
// vector even if the loader removed arguments before transferring control.
#[cfg(target_arch = "arm")]
global_asm!(
    r#"
    .text
    .arm
    .balign 4
    .globl _start
    .type _start, %function
_start:
    .cfi_startproc
    .cfi_undefined lr
    mov r1, r0
    mov r0, sp
    bic sp, r0, #7
    mov r11, #0
    bl {enter}
    udf #0
    .cfi_endproc
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

#[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    mv a1, a0
    mv a0, sp
    .option push
    .option norelax
    lla gp, __global_pointer$
    .option pop
    andi sp, sp, -16
    li ra, 0
    tail {enter}
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

#[cfg(target_arch = "loongarch64")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    move $a1, $a0
    move $a0, $sp
    bstrins.d $sp, $zero, 3, 0
    move $ra, $zero
    b {enter}
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

// r14 holds the finalizer rather than a return address. Provide a fresh
// caller save area below the initial argument vector.
#[cfg(target_arch = "s390x")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    lgr %r3, %r14
    lgr %r2, %r15
    lay %r15, -160(%r15)
    lghi %r14, 0
    stg %r14, 0(%r15)
    jg {enter}
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

// SPARC starts with a register window save area before argc. Pass its end
// before opening a call frame. V9 addresses also include a 2047-byte bias.
#[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    add %sp, {vector}, %o0
    mov %g1, %o1
    clr %fp
    call {enter}
     sub %sp, {frame}, %sp
    unimp 0
    .size _start, . - _start
"#,
    vector = const if cfg!(target_pointer_width = "64") { 2047 + 128 } else { 64 },
    frame = const if cfg!(target_pointer_width = "64") { 176 } else { 96 },
    enter = sym enter_program,
);

// A PIC MIPS callee needs its own address in t9. Compute it relative to
// the link register without relying on the interpreter's gp or t9.
#[cfg(any(
    target_arch = "mips",
    target_arch = "mips32r6",
    target_arch = "mips64",
    target_arch = "mips64r6"
))]
global_asm!(
    r#"
    .text
    .set push
    .set noreorder
    .globl __start, _start
    .type _start, %function
__start:
_start:
    move $5, $2
    bal 2f
     move $4, $sp
1:  .word {enter} - 1b
2:  lw $25, 0($31)
    .if {wide}
    daddu $25, $25, $31
    .else
    addu $25, $25, $31
    addiu $sp, $sp, -16
    .endif
    jr $25
     move $31, $zero
    .size _start, . - _start
    .set pop
"#,
    wide = const cfg!(target_pointer_width = "64") as usize,
    enter = sym enter_program,
);

// Preserve the loader's five register arguments and pass the original stack
// in r8. The Rust callee constructs libc's startup table and handles PIC.
#[cfg(target_arch = "powerpc")]
global_asm!(
    r#"
    .text
    .globl _start
    .type _start, %function
_start:
    mr 8, 1
    li 0, 0
    stwu 0, -16(1)
    mtlr 0
    b {enter}
    .size _start, . - _start
"#,
    enter = sym enter_program,
);

#[cfg(target_arch = "powerpc64")]
global_asm!(
    r#"
    .globl _start
    .type _start, %function
    .if {descriptor}
    .pushsection .opd,"aw"
    .balign 8
_start:
    .quad .Lboot, .TOC.@tocbase, 0
    .popsection
    .text
.Lboot:
    .else
    .text
_start:
    addis 2, 12, .TOC.-_start@ha
    addi 2, 2, .TOC.-_start@l
    .localentry _start, .-_start
    .endif
    mr 8, 1
    li 0, 0
    stdu 0, -128(1)
    mtlr 0
    b {enter}
"#,
    // Rust 1.89 reports an empty target_abi for the original big-endian port.
    descriptor = const cfg!(all(target_endian = "big", not(target_abi = "elfv2"))) as usize,
    enter = sym enter_program,
);

// Common prefix of dl_phdr_info. ELF32 puts p_flags after p_memsz.
#[repr(C)]
struct Image {
    bias: usize,
    name: *const u8,
    headers: *const ProgramHeader,
    count: u16,
}

#[repr(C)]
struct ProgramHeader {
    kind: u32,
    #[cfg(target_pointer_width = "64")]
    flags: u32,
    offset: usize,
    vaddr: usize,
    paddr: usize,
    filesz: usize,
    memsz: usize,
    #[cfg(target_pointer_width = "32")]
    flags: u32,
    align: usize,
}

type Vector = *const *const u8;
type Cleanup = unsafe extern "C" fn();
type Constructor = unsafe extern "C" fn(i32, Vector, Vector);

extern "C" {
    fn dl_iterate_phdr(
        callback: unsafe extern "C" fn(*const Image, usize, *mut usize) -> i32,
        data: *mut usize,
    ) -> i32;
    static __init_array_start: [Constructor; 0];
    static __init_array_end: [Constructor; 0];
    fn main(argc: i32, argv: Vector, envp: Vector) -> i32;
    #[cfg(not(any(target_arch = "powerpc", target_arch = "powerpc64")))]
    fn __libc_start_main(
        program: unsafe extern "C" fn(i32, Vector, Vector) -> i32,
        argc: i32,
        argv: Vector,
        init: Option<Constructor>,
        fini: Option<Cleanup>,
        loader_fini: Option<Cleanup>,
        stack_end: *const usize,
    ) -> !;
}

// glibc visits the executable first. Post-link tools can move PT_DYNAMIC
// without updating the link-time _DYNAMIC address embedded in the code.
unsafe extern "C" fn find_init(image: *const Image, _: usize, result: *mut usize) -> i32 {
    const DT_NULL: usize = 0;
    const DT_INIT: usize = 12;
    const PT_DYNAMIC: u32 = 2;
    let image = &*image;
    for index in 0..image.count as usize {
        let header = &*image.headers.add(index);
        if header.kind != PT_DYNAMIC {
            continue;
        }
        let entries = image.bias.wrapping_add(header.vaddr) as *const [usize; 2];
        for i in 0..header.memsz / core::mem::size_of::<[usize; 2]>() {
            let [tag, value] = entries.add(i).read();
            if tag == DT_NULL {
                break;
            }
            if tag == DT_INIT {
                result.write(image.bias.wrapping_add(value));
                break;
            }
        }
        break;
    }
    1
}

unsafe extern "C" fn initialize(argc: i32, argv: Vector, envp: Vector) {
    // Leave the loader's iteration lock before calling application code.
    let mut address = 0;
    dl_iterate_phdr(find_init, &mut address);
    if address != 0 {
        let init: Constructor = core::mem::transmute(address);
        init(argc, argv, envp);
    }
    // The interpreter has already run preinit and dependency constructors.
    let mut next = core::ptr::addr_of!(__init_array_start).cast::<Constructor>();
    let end = core::ptr::addr_of!(__init_array_end).cast::<Constructor>();
    while next != end {
        next.read()(argc, argv, envp);
        next = next.wrapping_add(1);
    }
}

#[cfg(not(any(target_arch = "powerpc", target_arch = "powerpc64")))]
unsafe extern "C" fn enter_program(stack: *const usize, loader_fini: Option<Cleanup>) -> ! {
    // Supply the callback even on older glibc. The interpreter owns fini.
    __libc_start_main(
        main,
        stack.read() as i32,
        stack.add(1).cast(),
        if cfg!(target_os = "hurd") {
            None
        } else {
            Some(initialize)
        },
        None,
        loader_fini,
        stack,
    )
}

#[cfg(any(target_arch = "powerpc", target_arch = "powerpc64"))]
unsafe extern "C" fn enter_program(
    argc: i32,
    argv: Vector,
    envp: Vector,
    auxv: *const usize,
    loader_fini: Option<Cleanup>,
    stack: *const usize,
) -> ! {
    #[repr(C)]
    struct Startup {
        small_data: usize,
        program: unsafe extern "C" fn(i32, Vector, Vector) -> i32,
        init: Constructor,
        fini: Option<Cleanup>,
    }
    static START: Startup = Startup {
        small_data: 0,
        program: main,
        init: initialize,
        fini: None,
    };
    extern "C" {
        fn __libc_start_main(
            argc: i32,
            argv: Vector,
            envp: Vector,
            auxv: *const usize,
            loader_fini: Option<Cleanup>,
            startup: *const Startup,
            stack: *const usize,
        ) -> !;
    }
    __libc_start_main(argc, argv, envp, auxv, loader_fini, &START, stack)
}
