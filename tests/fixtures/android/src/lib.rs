use std::ffi::c_void;

unsafe extern "C" {
    fn native_length(env: *mut c_void, text: *mut c_void) -> i32;
    #[cfg(feature = "cxx")]
    fn probe(value: i32) -> i32;
    #[cfg(feature = "memfd")]
    fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_example_Probe_length(
    env: *mut c_void,
    _class: *mut c_void,
    text: *mut c_void,
) -> i32 {
    unsafe { native_length(env, text) }
}

// Direct Rust import: the API floor must be enforced even without C headers.
#[cfg(feature = "memfd")]
#[unsafe(no_mangle)]
pub extern "C" fn create_fd() -> i32 {
    unsafe { memfd_create(c"probe".as_ptr(), 0) }
}

#[cfg(feature = "cxx")]
#[unsafe(no_mangle)]
pub extern "C" fn probe_cxx(value: i32) -> i32 {
    unsafe { probe(value) }
}
