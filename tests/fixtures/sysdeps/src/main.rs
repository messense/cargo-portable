use std::ffi::CStr;

#[cfg(target_os = "linux")]
fn jemalloc() -> bool {
    unsafe {
        let p = tikv_jemalloc_sys::malloc(100);
        let ok = !p.is_null() && tikv_jemalloc_sys::malloc_usable_size(p) >= 100;
        tikv_jemalloc_sys::free(p);
        ok
    }
}

#[cfg(not(target_os = "linux"))]
fn jemalloc() -> bool {
    true
}

fn main() {
    let input = b"hello hello hello hello";
    let mut packed = vec![0u8; 128];
    let mut packed_len = packed.len() as _;
    let mut out = vec![0u8; input.len()];
    let mut out_len = out.len() as _;
    let roundtrip = unsafe {
        libz_ng_sys::compress(packed.as_mut_ptr(), &mut packed_len, input.as_ptr(), input.len() as _) == 0
            && libz_ng_sys::uncompress(out.as_mut_ptr(), &mut out_len, packed.as_ptr(), packed_len) == 0
    } && out == input;
    let version = unsafe { CStr::from_ptr(libz_ng_sys::zlibVersion()) }.to_string_lossy();
    println!(
        "sysdeps jemalloc={} zng={} zlib={}",
        jemalloc(),
        roundtrip,
        version.split('.').next().unwrap_or_default()
    );
}
