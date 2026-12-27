//! Leading object for the legacy tables specified in lld-crt.md.
#![no_std]

use core::ptr::addr_of_mut;

// Rust privacy does not prevent ELF interposition by an RTLD_GLOBAL image.
core::arch::global_asm!(
    ".hidden __dso_handle",
    ".hidden {init}, {fini}",
    ".hidden {ctors}, {dtors}",
    ".hidden {up}, {down}",
    init = sym initialize,
    fini = sym finalize,
    ctors = sym INIT_HEAD,
    dtors = sym FINI_HEAD,
    up = sym INITIALIZER,
    down = sym FINALIZER,
);

#[no_mangle]
static mut __dso_handle: *mut u8 = addr_of_mut!(__dso_handle).cast();

#[used]
#[link_section = ".ctors"]
static mut INIT_HEAD: isize = -1;

#[used]
#[link_section = ".dtors"]
static mut FINI_HEAD: isize = -1;

extern "C" {
    static __CTOR_END__: usize;
    static __DTOR_END__: usize;
}

type Slot = Option<unsafe extern "C" fn()>;

// The linker concatenates separate objects. A Rust slice spanning them would
// require a single allocation. Walk addresses instead, excluding both marks.
fn slots(head: *mut isize, end: *const usize) -> impl DoubleEndedIterator<Item = usize> {
    let stride = core::mem::size_of::<Slot>();
    (head as usize + stride..end as usize).step_by(stride)
}

fn invoke(address: usize) {
    // SAFETY: The legacy ABI supplies aligned, relocated C function pointers
    // or whole zero words of padding. The image stays mapped during the hook.
    unsafe {
        if let Some(callback) = (address as *const Slot).read_volatile() {
            callback();
        }
    }
}

extern "C" fn initialize() {
    slots(addr_of_mut!(INIT_HEAD), &raw const __CTOR_END__)
        .rev()
        .for_each(invoke);
}

extern "C" fn finalize() {
    slots(addr_of_mut!(FINI_HEAD), &raw const __DTOR_END__).for_each(invoke);
}

#[used]
#[link_section = ".init_array"]
static INITIALIZER: extern "C" fn() = initialize;

#[used]
#[link_section = ".fini_array"]
static FINALIZER: extern "C" fn() = finalize;
