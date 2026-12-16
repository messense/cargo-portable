use std::io::Write;
fn main() {
    #[cfg(target_os = "macos")]
    core_foundation();
    let h = std::thread::spawn(|| std::env::args().count());
    let n = h.join().unwrap();
    let m: std::collections::HashMap<u32, String> = (0..3).map(|i| (i, i.to_string())).collect();
    std::fs::write(std::env::temp_dir().join("zl-test"), b"ok").unwrap();
    let t = std::time::SystemTime::now();
    let r = std::panic::catch_unwind(|| panic!("caught"));
    writeln!(std::io::stdout(), "hello args={n} map={} unwind_ok={} t={:?}", m.len(), r.is_err(), t.elapsed().is_ok()).unwrap();
}

#[cfg(target_os = "macos")]
fn core_foundation() {
    use std::ffi::c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        fn CFBooleanGetValue(value: *const c_void) -> u8;
        fn CFTimeZoneCopySystem() -> *const c_void;
        fn CFRelease(value: *const c_void);
    }

    unsafe {
        assert_ne!(CFBooleanGetValue(kCFBooleanTrue), 0);
        let zone = CFTimeZoneCopySystem();
        assert!(!zone.is_null());
        CFRelease(zone);
    }
}
