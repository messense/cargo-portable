//! Static LLVM unwinder for targets without a shared libgcc_s.

use std::path::Path;

use anyhow::{Result, ensure};

use crate::{Target, Toolchain, ar, clang, toolchain::run};

pub(crate) fn build(tc: &Toolchain, target: &Target, work: &Path, archive: &Path) -> Result<()> {
    let root = tc
        .sysroot
        .join("lib/rustlib/src/rust/src/llvm-project/libunwind");
    ensure!(
        root.is_dir(),
        "{target} requires rust-src with LLVM libunwind"
    );
    build_from_source(&clang::find(target)?, target, &root, work, archive)
}

pub(super) fn build_from_source(
    clang: &clang::Clang,
    target: &Target,
    root: &Path,
    work: &Path,
    archive: &Path,
) -> Result<()> {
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
        if target.libc == crate::Libc::Ohos {
            cmd.args(["-D_GNU_SOURCE", "-fvisibility=hidden"]);
        }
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
    ar::write(archive, &members, ar::Kind::Gnu)
}
