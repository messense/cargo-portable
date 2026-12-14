unsafe extern "C" {
    fn host_add(a: i32, b: i32) -> i32;
}

pub fn add(a: i32, b: i32) -> i32 {
    unsafe { host_add(a, b) }
}
