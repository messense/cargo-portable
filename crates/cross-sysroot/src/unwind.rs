//! Static LLVM unwinder for targets without a shared libgcc_s.

use std::path::Path;

use anyhow::Result;

use crate::{Target, ar, clang::Clang, toolchain::run};

pub(super) fn build(
    clang: &Clang,
    target: &Target,
    root: &Path,
    work: &Path,
    out: &Path,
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
    ar::write(&out.join("libunwind.a"), &members, ar::Kind::Gnu)
}
