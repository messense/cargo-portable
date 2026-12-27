// Linked into GNU shared objects even when C++ bypasses the C wrappers.
#![no_std]

extern "C" {
    static __dso_handle: *mut u8;
    static __portable_finalize: Option<unsafe extern "C" fn(*mut u8)>;
}

// The linker sees libc even inside scripts and response files. A weak
// relocation stays null if no provider exists. Keep the slot in assembly:
// Rust assumes the address of an extern function is never null.
core::arch::global_asm!(
    ".weak __cxa_finalize",
    ".pushsection .data.rel.ro,\"aw\"",
    ".balign {width}",
    // Match Rust's external access: MIPS O32 uses a different GOT relocation
    // for local labels. Keep the slot private to this image at runtime.
    ".globl __portable_finalize",
    ".hidden __portable_finalize",
    "__portable_finalize:",
    ".if {width} == 8",
    ".quad __cxa_finalize",
    ".else",
    ".long __cxa_finalize",
    ".endif",
    ".popsection",
    // A previously loaded RTLD_GLOBAL image must not supply our cleanup.
    ".hidden __portable_unregister",
    ".hidden __portable_fini_entry",
    width = const core::mem::size_of::<usize>(),
);

#[no_mangle]
unsafe extern "C" fn __portable_unregister() {
    // A null handle would finalize every image, not just the one unloading.
    if !__dso_handle.is_null() {
        if let Some(finalize) = __portable_finalize {
            finalize(__dso_handle);
        }
    }
}

// Linked before user objects, so reverse traversal runs this after ordinary
// destructors but before destructors with lower numeric priorities.
#[used]
#[no_mangle]
#[link_section = ".fini_array"]
static __portable_fini_entry: unsafe extern "C" fn() = __portable_unregister;
