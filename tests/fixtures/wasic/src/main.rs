unsafe extern "C" {
    fn wasi_fmt(buf: *mut u8, n: i32, a: i32, b: i32) -> i32;
}

fn main() {
    let mut buf = [0u8; 64];
    let n = unsafe { wasi_fmt(buf.as_mut_ptr(), buf.len() as i32, 2, 3) } as usize;
    println!("{}", std::str::from_utf8(&buf[..n]).unwrap());
}
