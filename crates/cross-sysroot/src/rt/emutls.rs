//! `__emutls_get_address`, which code compiled for emulated TLS (rustc and
//! clang on OpenBSD) calls for every thread-local access. A port of LLVM's
//! compiler-rt `emutls.c` (Apache-2.0 WITH LLVM-exception); rustc's
//! compiler_builtins lacks it there, as OpenBSD's libcompiler_rt.a has it.
#![no_std]

use core::ffi::c_void;
use core::ptr::{self, null_mut};
use core::sync::atomic::{AtomicUsize, Ordering};

// Like compiler-rt, let the dynamic linker select one implementation for
// the executable and its DSOs so they share the pthread key and slot counter.
core::arch::global_asm!(
    ".hidden __portable_emutls_get_address",
    ".weak __emutls_get_address",
    ".set __emutls_get_address, __portable_emutls_get_address",
);

type Key = core::ffi::c_int;

unsafe extern "C" {
    fn abort() -> !;
    fn free(p: *mut c_void);
    fn realloc(p: *mut c_void, size: usize) -> *mut c_void;
    fn posix_memalign(p: *mut *mut c_void, align: usize, size: usize) -> core::ffi::c_int;
    fn pthread_key_create(key: *mut Key, dtor: unsafe extern "C" fn(*mut c_void)) -> core::ffi::c_int;
    fn pthread_key_delete(key: Key) -> core::ffi::c_int;
    fn pthread_getspecific(key: Key) -> *mut c_void;
    fn pthread_setspecific(key: Key, value: *const c_void) -> core::ffi::c_int;
}

/// The control variable the compiler emits for each thread-local variable.
/// `index` is 0 until the variable is first used, then its 1-based slot.
#[repr(C)]
pub struct Control {
    size: usize,
    align: usize,
    index: AtomicUsize,
    value: *const u8,
}

/// Each thread's objects, freed by the key destructor.
#[repr(C)]
struct Array {
    skip_destructor_rounds: usize,
    size: usize,
    data: [*mut u8; 0],
}

/// Destructor rounds to wait before freeing the objects, so destructors of
/// other keys (such as std's thread-local destructors) can still use them.
const SKIP_DESTRUCTOR_ROUNDS: usize = 1;

/// The pthread key plus one, or 0 before the first access.
static KEY: AtomicUsize = AtomicUsize::new(0);
static OBJECTS: AtomicUsize = AtomicUsize::new(0);

fn key() -> Key {
    let k = KEY.load(Ordering::Acquire);
    if k != 0 {
        return (k - 1) as Key;
    }
    let mut new = 0;
    if unsafe { pthread_key_create(&mut new, destructor) } != 0 {
        unsafe { abort() }
    }
    match KEY.compare_exchange(0, new as usize + 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => new,
        Err(k) => {
            unsafe { pthread_key_delete(new) };
            (k - 1) as Key
        }
    }
}

unsafe fn data(array: *mut Array) -> *mut *mut u8 {
    unsafe { ptr::addr_of_mut!((*array).data).cast() }
}

unsafe extern "C" fn destructor(p: *mut c_void) {
    let array = p.cast::<Array>();
    unsafe {
        if (*array).skip_destructor_rounds > 0 {
            (*array).skip_destructor_rounds -= 1;
            pthread_setspecific(key(), p);
        } else {
            for i in 0..(*array).size {
                free((*data(array).add(i)).cast());
            }
            free(p);
        }
    }
}

/// The thread's array, grown to hold `index` objects.
unsafe fn array(index: usize) -> *mut Array {
    let key = key();
    let old = unsafe { pthread_getspecific(key) }.cast::<Array>();
    let old_size = if old.is_null() {
        0
    } else {
        unsafe { (*old).size }
    };
    if index <= old_size {
        return old;
    }
    // Round the allocation up to 16 words, header included.
    let size = ((index + 2 + 15) & !15) - 2;
    let bytes = size_of::<Array>() + size * size_of::<*mut u8>();
    let array = unsafe { realloc(old.cast(), bytes) }.cast::<Array>();
    if array.is_null() {
        unsafe { abort() }
    }
    unsafe {
        if old.is_null() {
            (*array).skip_destructor_rounds = SKIP_DESTRUCTOR_ROUNDS;
        }
        ptr::write_bytes(data(array).add(old_size), 0, size - old_size);
        (*array).size = size;
        pthread_setspecific(key, array.cast());
    }
    array
}

unsafe fn allocate(control: &Control) -> *mut u8 {
    let align = control.align.max(size_of::<*mut u8>());
    if !align.is_power_of_two() {
        unsafe { abort() }
    }
    let mut p = null_mut();
    if unsafe { posix_memalign(&mut p, align, control.size) } != 0 {
        unsafe { abort() }
    }
    let p = p.cast::<u8>();
    unsafe {
        if control.value.is_null() {
            ptr::write_bytes(p, 0, control.size);
        } else {
            ptr::copy_nonoverlapping(control.value, p, control.size);
        }
    }
    p
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __portable_emutls_get_address(control: &Control) -> *mut u8 {
    let mut index = control.index.load(Ordering::Acquire);
    if index == 0 {
        // A racing thread may win; its slot is used and this one wasted.
        let new = OBJECTS.fetch_add(1, Ordering::Relaxed) + 1;
        index = match control
            .index
            .compare_exchange(0, new, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => new,
            Err(i) => i,
        };
    }
    unsafe {
        let slot = data(array(index)).add(index - 1);
        if (*slot).is_null() {
            *slot = allocate(control);
        }
        *slot
    }
}
