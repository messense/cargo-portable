//! FreeBSD startup and export policy. Do not make private ABI linkable just because
//! it is present in the release sets.

use crate::cabi::Export;

/// Dynamic path of releng/13.0 lib/csu/amd64/crt1_c.c and common/ignore_init.c.
/// ld-elf runs constructors, which may already have replaced `environ`.
pub(super) const AMD64_13_START: &str = r#"#![no_std]
type Cleanup = unsafe extern "C" fn();
unsafe extern "C" {
    static mut environ: *mut *mut u8;
    static mut __progname: *mut u8;
    fn atexit(cleanup: Cleanup) -> i32;
    fn main(argc: i32, argv: *mut *mut u8, env: *mut *mut u8) -> i32;
    fn exit(status: i32) -> !;
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start(ap: *mut *mut u8, cleanup: Cleanup) -> ! {
    unsafe {
        let argc = *ap.cast::<usize>();
        let argv = ap.add(1);
        let env = argv.add(argc + 1);
        if environ.is_null() { environ = env; }
        if argc > 0 && !(*argv).is_null() {
            let mut p = *argv;
            __progname = p;
            while *p != 0 {
                if *p == b'/' { __progname = p.add(1); }
                p = p.add(1);
            }
        }
        atexit(cleanup);
        exit(main(argc as i32, argv, env))
    }
}
"#;

pub(super) fn expose(lib: &str, export: &Export<'_>) -> bool {
    match export.version {
        None => true,
        // snmalloc uses these non-interposed libc syscalls, including on
        // FreeBSD 15 where libsys also exports them.
        Some("FBSDprivate_1.0") => {
            lib == "c" && matches!(export.name, "__sys_writev" | "__sys_fsync")
        }
        Some(version) => version.starts_with("FBSD_"),
    }
}
