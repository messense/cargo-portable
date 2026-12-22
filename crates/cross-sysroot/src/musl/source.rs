//! The static libc and crt subset of musl 1.2.5's Makefile, without a
//! dependency on a POSIX shell, GNU make or a host ELF archiver.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{Target, ar, clang, toolchain::run};

fn headers(src: &Path, arch: &str) -> Result<()> {
    let bits = src.join("obj/include/bits");
    fs::create_dir_all(&bits)?;
    let inputs = src.join("arch").join(arch).join("bits");
    let mut calls = fs::read_to_string(inputs.join("syscall.h.in"))?;
    for line in calls.clone().lines().filter(|l| l.contains("__NR_")) {
        writeln!(calls, "{}", line.replacen("__NR_", "SYS_", 1))?;
    }
    fs::write(bits.join("syscall.h"), calls)?;
    fs::write(src.join("obj/version.h"), "#define VERSION \"1.2.5\"\n")?;

    // tools/mkalltypes.sed guards each declaration with its own feature test.
    let mut types = String::new();
    for file in [
        inputs.join("alltypes.h.in"),
        src.join("include/alltypes.h.in"),
    ] {
        for line in fs::read_to_string(file)?.lines() {
            let Some((kind @ ("TYPEDEF" | "STRUCT" | "UNION"), decl)) = line.split_once(' ') else {
                writeln!(types, "{line}")?;
                continue;
            };
            let kind = kind.to_ascii_lowercase();
            let name = if kind == "typedef" {
                decl.split_whitespace()
                    .next_back()
                    .context("missing typedef")?
                    .trim_end_matches(';')
                    .to_owned()
            } else {
                format!(
                    "{kind}_{}",
                    decl.split_whitespace().next().context("missing tag")?
                )
            };
            writeln!(
                types,
                "#if defined(__NEED_{name}) && !defined(__DEFINED_{name})\n{kind} {decl}\n#define __DEFINED_{name}\n#endif"
            )?;
        }
    }
    fs::write(bits.join("alltypes.h"), types)?;
    Ok(())
}

// Architecture-specific assembly or C replaces a generic C file with the
// same stem in the same source directory, not in unrelated directories.
fn sources(src: &Path, arch: &str) -> Result<Vec<PathBuf>> {
    let mut dirs = vec![src.join("crt"), src.join("src/malloc/mallocng")];
    if src.join("arch").join(arch).join("arch.mak").is_file() {
        dirs.push(src.join("compat/time32"));
    }
    for entry in fs::read_dir(src.join("src"))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    let mut files = BTreeMap::new();
    for dir in dirs {
        for sub in [&dir, &dir.join(arch)] {
            if !sub.is_dir() {
                continue;
            }
            for entry in fs::read_dir(sub)? {
                let path = entry?.path();
                match path.extension().and_then(|s| s.to_str()) {
                    Some("c") => (),
                    Some("s" | "S") if sub != &dir => (),
                    _ => continue,
                }
                files.insert(dir.join(path.file_stem().unwrap()), path);
            }
        }
    }
    Ok(files.into_values().collect())
}

pub(super) fn build(target: &Target, src: &Path, lib: &Path) -> Result<()> {
    let arch = match target.arch() {
        "arm" | "armv5te" | "armv7" | "thumbv7neon" => "arm",
        "aarch64_be" => "aarch64",
        "i586" | "i686" => "i386",
        "mipsel" => "mips",
        "mips64el" => "mips64",
        "powerpc64le" => "powerpc64",
        "riscv32gc" => "riscv32",
        "riscv64gc" => "riscv64",
        arch => arch,
    };
    headers(src, arch)?;
    fs::create_dir(lib)?;
    let clang = clang::find(target)?;
    let files = sources(src, arch)?;
    let crt = src.join("crt");
    let obj = |i: usize| src.join(format!("obj/{i}.o"));
    let compile = |i: usize, path: &Path| {
        let mut cmd = clang.assembler_command(target);
        cmd.current_dir(src).arg(format!("-Iarch/{arch}")).args([
            "-Iarch/generic",
            "-Iobj",
            "-Isrc/include",
            "-Isrc/internal",
            "-Iobj/include",
            "-Iinclude",
            "-std=c99",
            "-ffreestanding",
            "-nostdinc",
            "-D_XOPEN_SOURCE=700",
            "-Os",
            "-w",
            "-fno-stack-protector",
            "-fno-strict-aliasing",
            "-frounding-math",
            "-Qunused-arguments",
        ]);
        if arch == "arm" {
            cmd.arg("-mimplicit-it=always");
        }
        if path.starts_with(&crt) {
            cmd.arg("-DCRT");
            if path.file_stem().unwrap() != "crt1" {
                cmd.arg("-fPIC");
            }
        }
        run(cmd.arg("-c").arg(path).arg("-o").arg(obj(i)))
    };
    std::thread::scope(|scope| -> Result<()> {
        let mut workers = Vec::new();
        for start in 0..4 {
            let jobs = files.iter().enumerate().skip(start).step_by(4);
            workers.push(scope.spawn(move || -> Result<()> {
                for (i, path) in jobs {
                    compile(i, path)?;
                }
                Ok(())
            }));
        }
        for worker in workers {
            worker.join().unwrap()?;
        }
        Ok(())
    })?;
    let mut members = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let name = path.with_extension("o");
        let name = name.file_name().unwrap();
        if path.starts_with(&crt) {
            fs::rename(obj(i), lib.join(name))?;
        } else {
            members.push((name.to_string_lossy().into_owned(), fs::read(obj(i))?));
        }
    }
    ar::write(&lib.join("libc.a"), &members, ar::Kind::Gnu)
}
