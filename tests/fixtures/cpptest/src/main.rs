unsafe extern "C" { fn cpp_work(out: *mut u8, n: i32) -> i32; }
fn main() {
    let mut b = [0u8; 128];
    let n = unsafe { cpp_work(b.as_mut_ptr(), 128) } as usize;
    println!("from C++: {}", std::str::from_utf8(&b[..n]).unwrap());
}
