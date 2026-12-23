use std::ffi::{CString, c_char};
use std::os::unix::ffi::OsStrExt;

unsafe extern "C" {
    fn probe(path: *const c_char) -> i64;
}

fn main() {
    let path = std::env::args_os().next().unwrap();
    let size = std::fs::metadata(&path).unwrap().len();
    let path = CString::new(path.as_bytes()).unwrap();
    let result = std::thread::spawn(move || unsafe { probe(path.as_ptr()) })
        .join()
        .unwrap();
    assert_eq!(result, size as i64);
    println!("joined ptr={} stat size={size}", size_of::<usize>());
    std::panic::set_hook(Box::new(|_| println!("panic hook")));
    let err = std::panic::catch_unwind(|| panic!("expected")).unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"expected"));
    println!("caught expected panic");
}
