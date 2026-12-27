//! Static LLVM unwinder for targets without a shared libgcc_s.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Result, ensure};

use crate::{Target, Toolchain, ar, clang, data::hex_sha256, toolchain::run};

pub(crate) fn build(
    tc: &Toolchain,
    clang: &clang::Clang,
    target: &Target,
    work: &Path,
    archive: &Path,
) -> Result<()> {
    let root = tc
        .sysroot
        .join("lib/rustlib/src/rust/src/llvm-project/libunwind");
    ensure!(
        root.is_dir(),
        "{target} requires rust-src with LLVM libunwind"
    );
    if !target.triple.contains("-vega-") {
        return build_from_source(clang, target, &root, work, archive);
    }

    // Compile the bytes we measured. A later rustup update must not change
    // the provenance of an already cached archive.
    let snapshot = work.join("libunwind");
    let mut files = BTreeMap::new();
    let mut pending = vec![String::new()];
    while let Some(dir) = pending.pop() {
        fs::create_dir(snapshot.join(&dir))?;
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 libunwind path"))?;
            let path = format!("{dir}{name}");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(format!("{path}/"));
            } else {
                ensure!(kind.is_file(), "unexpected libunwind input: {path}");
                let bytes = fs::read(entry.path())?;
                fs::write(snapshot.join(&path), &bytes)?;
                files.insert(path, hex_sha256(&bytes));
            }
        }
    }
    fs::write(
        archive.with_extension("sources.json"),
        serde_json::to_vec(&files)?,
    )?;
    if files.contains_key("LICENSE.TXT") {
        fs::copy(
            snapshot.join("LICENSE.TXT"),
            archive.with_extension("LICENSE"),
        )?;
    }
    build_from_source(clang, target, &snapshot, work, archive)
}

pub(super) fn build_from_source(
    clang: &clang::Clang,
    target: &Target,
    root: &Path,
    work: &Path,
    archive: &Path,
) -> Result<()> {
    let flags = clang.target_flags(target, None)?;
    let sources = vec![
        "libunwind.cpp",
        "Unwind-EHABI.cpp",
        "UnwindLevel1.c",
        "UnwindLevel1-gcc-ext.c",
        "UnwindRegistersRestore.S",
        "UnwindRegistersSave.S",
    ];
    let members = crate::parallel::try_map(sources, |src| {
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
        Ok((name, std::fs::read(obj)?))
    })?;
    ar::write(archive, &members, ar::Kind::Gnu)
}
