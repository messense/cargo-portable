// Compiled as a separate target object by Toolchain::compile_obj.
#![no_std]

use core::arch::global_asm;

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

// Common ELF64 prefix of dl_phdr_info on both supported ABIs.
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
    flags: u32,
    offset: usize,
    vaddr: usize,
    paddr: usize,
    filesz: usize,
    memsz: usize,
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
    fn __libc_start_main(
        program: unsafe extern "C" fn(i32, Vector, Vector) -> i32,
        argc: i32,
        argv: Vector,
        init: Constructor,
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

unsafe extern "C" fn enter_program(stack: *const usize, loader_fini: Option<Cleanup>) -> ! {
    // Supply the callback even on older glibc. The interpreter owns fini.
    __libc_start_main(
        main,
        stack.read() as i32,
        stack.add(1).cast(),
        initialize,
        None,
        loader_fini,
        stack,
    )
}
