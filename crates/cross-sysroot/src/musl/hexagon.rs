//! Standalone Hexagon C has no rustup CRT, libc or compiler_builtins.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};

use crate::{Target, ar, cache, clang, compiler_rt, download, env_vars, toolchain};

const PORT: &str = "4c0a9dc9cd1f5fa47ca4aa12e797c27fe9c66418";
const PORT_SHA: &str = "88d2c2a018e10c454b04c2ae2ec8f36bad8baddca5bb1bffe81621ace1206644";
const RT_URL: &str = "https://github.com/llvm/llvm-project/releases/download/llvmorg-20.1.8/compiler-rt-20.1.8.src.tar.xz";
const RT_SHA: &str = "15277402f6fd63397c0917a5c7171cda82d16d226094b828c1ed0f58f73b9c69";

fn archive(url: String, sha: &str) -> Result<Vec<u8>> {
    let dir = cache::checked_entry(
        &cache::root()?,
        &format!("sources/hexagon-{sha}"),
        |dir| {
            ensure!(
                download::check_sha256(&fs::read(dir.join("archive"))?, sha).is_ok(),
                "invalid SHA-256 for {url}"
            );
            Ok(())
        },
        |dir| {
            ensure!(
                !download::offline()?,
                "missing Hexagon source offline: {url}; run the link online first"
            );
            let (_, bytes) = download::fetch_any_verified(std::slice::from_ref(&url), Some(sha))?;
            Ok(fs::write(dir.join("archive"), bytes)?)
        },
    )?;
    Ok(fs::read(dir.join("archive"))?)
}

fn port_file(path: &Path) -> Option<PathBuf> {
    [
        "arch/hexagon",
        "src/fenv/hexagon",
        "src/setjmp/hexagon",
        "src/signal/hexagon",
        "src/thread/hexagon",
    ]
    .iter()
    .any(|dir| path.starts_with(dir))
    .then(|| path.to_owned())
}

pub(super) fn command(clang: &clang::Clang, target: &Target) -> std::process::Command {
    let mut cmd = clang.assembler_command(target);
    for var in env_vars::CLANG_INCLUDE_PATHS {
        cmd.env_remove(var);
    }
    cmd
}

fn key(id: &str) -> String {
    format!("musl-runtime/hexagon-static-{}-{id}", crate::VERSION)
}

pub(crate) fn runtime(target: &Target) -> Result<PathBuf> {
    let mut clang = match clang::for_driver(target, None, |_, _| {}) {
        Ok(clang) => clang,
        Err(err) => {
            // An object-only link can still use the last successful selection
            // for this CLANG override if the compiler is no longer installed.
            if let Some(id) = compiler_rt::last_driver(target) {
                let lib = cache::root()?.join(key(&id)).join("lib");
                if lib.join("libcompiler_rt.a").is_file() {
                    return Ok(lib);
                }
            }
            return Err(err);
        }
    };
    if clang.exe.components().count() == 1
        && let Some(path) = clang.exe.to_str().and_then(toolchain::which)
    {
        clang.exe = path;
    }
    clang.exe = std::path::absolute(&clang.exe)?;
    let version = clang.version()?;
    let id = compiler_rt::identity((&clang.exe, &version));
    let runtime = super::build_runtime(&key(&id), |src, lib| {
        // Use only the port, not the fork's older generic libc and math.
        let url = format!("https://codeload.github.com/qualcomm/musl/tar.gz/{PORT}");
        let bytes = archive(url, PORT_SHA)?;
        download::unpack_tar(flate2::read::GzDecoder::new(&bytes[..]), src, 1, port_file)?;
        // The port predates Linux 6.5. musl 1.2.5 requires this asm-generic syscall.
        let mut calls = fs::OpenOptions::new()
            .append(true)
            .open(src.join("arch/hexagon/bits/syscall.h.in"))?;
        writeln!(calls, "\n#define __NR_fchmodat2 452")?;
        builtins(target, &clang, src, lib)?;
        super::source::build(target, &clang, src, lib)
    })?;
    compiler_rt::remember(target, &id);
    Ok(runtime)
}

fn builtins(target: &Target, clang: &clang::Clang, src: &Path, lib: &Path) -> Result<()> {
    let rt = src.join("builtins");
    download::unpack_tar_xz(&archive(RT_URL.into(), RT_SHA)?, &rt, 1, |path| {
        path.strip_prefix("lib/builtins").ok().map(Path::to_owned)
    })?;
    // LLVM's Hexagon assembly supplies division, floating-point and register
    // save/restore helpers. Complex arithmetic and powi need generic C routines.
    let mut files = fs::read_dir(rt.join("hexagon"))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    files.extend(
        [
            "muldc3.c",
            "mulsc3.c",
            "divdc3.c",
            "divsc3.c",
            "powidf2.c",
            "powisf2.c",
        ]
        .map(|f| rt.join(f)),
    );
    let members =
        crate::parallel::try_map(files.into_iter().enumerate().collect(), |(idx, path)| {
            let obj = rt.join(format!("builtin_{idx}.o"));
            let mut cmd = command(clang, target);
            cmd.args(["-ffreestanding", "-nostdlibinc", "-Os", "-c"]);
            if let Some(headers) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(headers);
            }
            toolchain::run(cmd.arg(&path).arg("-o").arg(&obj))?;
            let name = path.with_extension("o");
            Ok((
                name.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(&obj)?,
            ))
        })?;
    ar::write(&lib.join("libcompiler_rt.a"), &members, ar::Kind::Gnu)
}

#[test]
fn overlay_selects_only_regular_hexagon_port_files() {
    let mut tar = tar::Builder::new(Vec::new());
    for file in [
        "arch/hexagon/bits/test.h",
        "arch/hexagon2/test.h",
        "src/thread/hexagon/test.s",
        "src/math/hexagon/test.c",
        "src/thread/test.c",
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("fork/{file}"), &b"x"[..])
            .unwrap();
    }
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    tar.append_link(&mut link, "fork/arch/hexagon/link.h", "bits/test.h")
        .unwrap();
    let bytes = tar.into_inner().unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        download::unpack_tar(&bytes[..], dir.path(), 1, port_file).unwrap(),
        2
    );
    assert!(dir.path().join("arch/hexagon/bits/test.h").is_file());
    assert!(dir.path().join("src/thread/hexagon/test.s").is_file());
}
