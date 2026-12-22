//! Vega has no shared libgcc_s. Build the static LLVM unwinder requested
//! by Rust's `unwind` crate from the same rust-src used for build-std.

use std::path::Path;

use anyhow::{Result, ensure};

use crate::{Target, Toolchain, ar, clang, toolchain::run};

pub(super) fn build_unwind(tc: &Toolchain, target: &Target, work: &Path, out: &Path) -> Result<()> {
    let root = tc
        .sysroot
        .join("lib/rustlib/src/rust/src/llvm-project/libunwind");
    ensure!(root.is_dir(), "Vega requires rust-src with LLVM libunwind");
    let clang = clang::find(target)?;
    let flags = clang.target_flags(target, None)?;
    let mut members = Vec::new();
    for src in [
        "libunwind.cpp",
        "Unwind-EHABI.cpp",
        "UnwindLevel1.c",
        "UnwindLevel1-gcc-ext.c",
        "UnwindRegistersRestore.S",
        "UnwindRegistersSave.S",
    ] {
        let name = format!("{src}.o");
        let obj = work.join(&name);
        let mut cmd = clang.command();
        cmd.args(&flags).arg("-I").arg(root.join("include")).args([
            "-O2",
            "-fPIC",
            "-D_LIBUNWIND_IS_NATIVE_ONLY",
            "-DNDEBUG",
            "-funwind-tables",
            "-ffunction-sections",
            "-fdata-sections",
        ]);
        if src.ends_with(".cpp") {
            cmd.args(["-std=c++17", "-fno-exceptions", "-fno-rtti", "-nostdinc++"]);
        } else if src.ends_with(".c") {
            cmd.args(["-std=c99", "-fexceptions"]);
        }
        run(cmd
            .arg("-c")
            .arg(root.join("src").join(src))
            .arg("-o")
            .arg(&obj))?;
        members.push((name, std::fs::read(obj)?));
    }
    ar::write(&out.join("libunwind.a"), &members, ar::Kind::Gnu)
}
