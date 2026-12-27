//! Public GNU calls that require a local adapter in each linked image.
//! See tests/startup/README.md for the ABI observations behind these bridges.

use super::{BTreeMap, BTreeSet, GlibcVersion, GnuArch};

pub(super) fn sources(
    arch: &GnuArch,
    version: GlibcVersion,
    libc: &BTreeSet<&str>,
) -> BTreeMap<String, String> {
    let mut objects = BTreeMap::new();
    let mut emit = |name: &str, import: &str, args: &str, abi: &str, call: &str, result: &str| {
        if !libc.contains(import) {
            return;
        }
        let source = format!(
            r#"#![no_std]
#![allow(dead_code)]
type Callback = Option<unsafe extern "C" fn()>;
type Path = *const u8;
type Buffer = *mut u8;
extern "C" {{
    static __dso_handle: *mut u8;
    fn {import}({abi}) -> {result};
}}
core::arch::global_asm!(".hidden {name}");
#[no_mangle]
pub unsafe extern "C" fn {name}({args}) -> {result} {{
    {import}({call})
}}
"#
        );
        objects.insert(name.to_owned(), source);
    };

    // Registration belongs to the calling image, including when loaded by dlopen.
    emit(
        "atexit",
        "__cxa_atexit",
        "f: Callback",
        "f: Callback, arg: *mut u8, owner: *mut u8",
        "f, core::ptr::null_mut(), __dso_handle",
        "i32",
    );
    emit(
        "at_quick_exit",
        "__cxa_at_quick_exit",
        "f: Callback",
        "f: Callback, owner: *mut u8",
        "f, __dso_handle",
        "i32",
    );
    emit(
        "pthread_atfork",
        "__register_atfork",
        "before: Callback, parent: Callback, child: Callback",
        "before: Callback, parent: Callback, child: Callback, owner: *mut u8",
        "before, parent, child, __dso_handle",
        "i32",
    );
    emit(
        "__stack_chk_fail_local",
        "__stack_chk_fail",
        "",
        "",
        "",
        "!",
    );

    // Newer libc exports the public names. Do not shadow them or time64 redirects.
    if version < GlibcVersion::new(2, 33, 0) {
        for (public, legacy, args, pass) in [
            ("stat", "__xstat", "path: Path, out: Buffer", "path, out"),
            ("lstat", "__lxstat", "path: Path, out: Buffer", "path, out"),
            ("fstat", "__fxstat", "fd: i32, out: Buffer", "fd, out"),
            (
                "fstatat",
                "__fxstatat",
                "fd: i32, path: Path, out: Buffer, flags: i32",
                "fd, path, out, flags",
            ),
        ] {
            for suffix in ["", "64"] {
                emit(
                    &format!("{public}{suffix}"),
                    &format!("{legacy}{suffix}"),
                    args,
                    &format!("layout: i32, {args}"),
                    &format!("{}, {pass}", arch.stat_ver),
                    "i32",
                );
            }
        }
        // dev_t remains 64 bits on ILP32. The legacy ABI takes its address.
        for (suffix, dir, fd) in [("", "", ""), ("at", "dir: i32, ", "dir, ")] {
            emit(
                &format!("mknod{suffix}"),
                &format!("__xmknod{suffix}"),
                &format!("{dir}path: Path, mode: u32, device: u64"),
                &format!("layout: i32, {dir}path: Path, mode: u32, device: *const u64"),
                &format!("{}, {fd}path, mode, &device", arch.mknod_ver),
                "i32",
            );
        }
    }
    objects
}
