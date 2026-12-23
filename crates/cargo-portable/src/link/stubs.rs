use std::path::{Path, PathBuf};

use anyhow::Result;
use cross_sysroot::{Libc, stub_libs};

use super::elf::source_musl;
use crate::wrapper::Config;

impl Config {
    /// Let the linker find libraries that build scripts written for gcc name but
    /// the target has under another name or inside its C library. Return search
    /// directories before and after the caller's, respectively.
    pub fn stub_lib_dirs(&self, stdcxx: Option<&Path>) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
        let mut early = Vec::new();
        let mut late = Vec::new();
        let empty = |names: &[&'static str]| names.iter().map(|name| (*name, None)).collect();
        let mut libs: Vec<(&str, Option<&Path>)> = match self.target.libc {
            // musl folds these into libc.a. Rustup ships no empty archives for them.
            Libc::Musl | Libc::Ohos => empty(&[
                "m", "pthread", "dl", "rt", "util", "crypt", "resolv", "xnet",
            ]),
            Libc::Wasi => empty(&["m", "pthread"]),
            // libroot includes libc, libm, pthreads and dlopen.
            Libc::Haiku => empty(&["c", "m", "pthread", "dl", "rt", "gcc"]),
            // compiler_builtins stands in for the libgcc.a that rustc names on
            // powerpc64le FreeBSD.
            Libc::Bsd(..) => empty(&["gcc"]),
            _ => Vec::new(),
        };
        // Only rustup ships a static LLVM unwinder in place of GCC's.
        let unwinder = self.target_libdir().join("self-contained/libunwind.a");
        if self.target.libc == Libc::Musl && source_musl(self.sysroot.as_deref()).is_none() {
            libs.push(("gcc_s", Some(&unwinder)));
        }
        if !libs.is_empty() {
            early.push(stub_libs(&libs)?);
        }
        // Keep this separate so prepare --cxx also warms plain C and Rust links.
        if self.target.is_elf()
            && let Some(archive) = stdcxx
        {
            early.push(stub_libs(&[("stdc++", Some(archive))])?);
        }
        // Compiler-rt and compiler_builtins satisfy these calls. Search last so
        // a library the caller supplies still wins.
        if matches!(self.target.libc, Libc::Glibc(_) | Libc::Musl | Libc::Ohos) {
            late.push(stub_libs(&[("atomic", None), ("gcc", None)])?);
        } else if self.target.is_elf() || matches!(self.target.libc, Libc::Android(_) | Libc::Mingw)
        {
            late.push(stub_libs(&[("atomic", None)])?);
        }
        Ok((early, late))
    }
}
