use std::path::Path;

use anyhow::Result;
use cross_sysroot::{Libc, stub_libs};

use super::LinkEnv;
use super::elf::source_musl;

/// Let the linker find libraries that build scripts written for gcc name but
/// the target has under another name or inside its C library. `stdcxx` is the
/// archive that `-lstdc++` stands for.
pub(crate) fn add_stub_libs(env: &mut LinkEnv, stdcxx: Option<&Path>) -> Result<()> {
    let empty = |names: &[&'static str]| names.iter().map(|name| (*name, None)).collect();
    let mut libs: Vec<(&str, Option<&Path>)> = match env.target.libc {
        // musl folds these into libc.a. Rustup ships no empty archives for them.
        Libc::Musl => empty(&[
            "m", "pthread", "dl", "rt", "util", "crypt", "resolv", "xnet",
        ]),
        Libc::Wasi => empty(&["m", "pthread"]),
        // compiler_builtins stands in for the libgcc.a that rustc names on
        // powerpc64le FreeBSD.
        Libc::Bsd(..) => empty(&["gcc"]),
        _ => Vec::new(),
    };
    // Only rustup ships a static LLVM unwinder in place of GCC's.
    let unwinder = env.rust_libdir.join("self-contained/libunwind.a");
    if env.target.libc == Libc::Musl && source_musl(env).is_none() {
        libs.push(("gcc_s", Some(&unwinder)));
    }
    libs.extend(stdcxx.map(|archive| ("stdc++", Some(archive))));
    if !libs.is_empty() {
        env.extra_lib_dirs.push(stub_libs(&libs)?);
    }
    // The sysroot's compiler-rt helpers satisfy these calls. Search last, so a
    // libatomic the caller supplies still wins.
    if env.target.is_elf() || matches!(env.target.libc, Libc::Android(_) | Libc::Mingw) {
        env.late_lib_dirs.push(stub_libs(&[("atomic", None)])?);
    }
    Ok(())
}
