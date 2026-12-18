//! Some compiler_builtins objects (e.g. __divti3) reference Rust's unwind
//! personality even when linked into plain C. There are no Rust cleanups or
//! handlers in these helpers, so tell the unwinder to keep searching.
#![no_std]

#[cfg(not(windows))]
core::arch::global_asm!(
    ".weak rust_eh_personality",
    ".hidden rust_eh_personality",
    ".hidden __portable_eh_personality",
    ".set rust_eh_personality, __portable_eh_personality",
);

#[cfg(not(windows))]
#[unsafe(no_mangle)]
pub extern "C" fn __portable_eh_personality() -> i32 {
    8 // _URC_CONTINUE_UNWIND
}

#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() -> i32 {
    1 // ExceptionContinueSearch (SEH)
}
