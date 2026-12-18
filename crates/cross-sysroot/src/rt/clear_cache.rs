//! `__clear_cache`, which `__builtin___clear_cache` calls after writing code
//! (JITs, libffi closures). A port of LLVM 19's compiler-rt `clear_cache.c`
//! (Apache-2.0 WITH LLVM-exception); rustc's compiler_builtins lacks it.
#![no_std]

use core::arch::asm;

core::arch::global_asm!(".hidden __clear_cache");

/// Clean the data cache to the point of unification, then invalidate the
/// instruction cache, line by line, using the line sizes in CTR_EL0.
#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __clear_cache(start: *mut u8, end: *mut u8) {
    let (start, end) = (start as u64, end as u64);
    let ctr: u64;
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
    // IDC: no data cache clean needed for coherence.
    if ctr >> 28 & 1 == 0 {
        let line = 4u64 << (ctr >> 16 & 15);
        let mut a = start & !(line - 1);
        while a < end {
            unsafe { asm!("dc cvau, {}", in(reg) a, options(nostack)) };
            a += line;
        }
    }
    unsafe { asm!("dsb ish", options(nostack)) };
    // DIC: no instruction cache invalidation needed for coherence.
    if ctr >> 29 & 1 == 0 {
        let line = 4u64 << (ctr & 15);
        let mut a = start & !(line - 1);
        while a < end {
            unsafe { asm!("ic ivau, {}", in(reg) a, options(nostack)) };
            a += line;
        }
        unsafe { asm!("dsb ish", options(nostack)) };
    }
    unsafe { asm!("isb sy", options(nostack)) };
}

/// Linux 32-bit ARM flushes through the `cacheflush` system call. The
/// syscall number goes in r7, which Thumb code reserves as the frame pointer
/// and inline asm cannot take as an operand, so the asm saves and restores it.
#[cfg(target_arch = "arm")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __clear_cache(start: *mut u8, end: *mut u8) {
    unsafe {
        asm!(
            "mov {tmp}, r7",
            "mov r7, {nr}",
            "svc #0",
            "mov r7, {tmp}",
            nr = in(reg) 0x0f_0002,
            tmp = out(reg) _,
            inlateout("r0") start => _,
            in("r1") end,
            in("r2") 0,
            options(nostack),
        );
    }
}
