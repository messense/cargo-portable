//! OpenHarmony links the system's dynamic musl and a static LLVM unwinder.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{Target, Toolchain, cache, clang, data, elf, musl, toolchain::run, unwind};

pub(super) const TRIPLES: [&str; 4] = [
    "aarch64-unknown-linux-ohos",
    "armv7-unknown-linux-ohos",
    "x86_64-unknown-linux-ohos",
    "loongarch64-unknown-linux-ohos",
];

pub(super) fn prepare(tc: &Toolchain, target: &Target) -> Result<PathBuf> {
    let pack = data::part_for(target, target.pack_part())?;
    let cc = clang::find_with_probe(target, Some(&tc.into()))
        .context("OpenHarmony startup and libunwind require Clang")?;
    let id = cache::hash_parts([
        data::id(&pack, target.pack_part()).as_bytes(),
        pack.as_os_str().as_encoded_bytes(),
        cc.version()?.as_bytes(),
        crate::rust_version(tc).as_bytes(),
    ]);
    let key = format!("ohos/{}-{id}-{}", target.triple, crate::VERSION);
    cache::entry(&key, |out| {
        let work = out.join("work");
        fs::create_dir(&work)?;
        let sources = pack.join("ohos");
        let stubs = elf::Stubs {
            tc,
            target,
            work: &work,
            out,
        };
        let abi = if target.is_64_bit() { "lp64" } else { "arm" };
        let symbols = fs::read_to_string(sources.join(format!("{abi}.symbols")))?;
        let mut asm = String::from(".text\n");
        for row in symbols.lines() {
            let (name, size) = row.split_once(' ').context("invalid OHOS symbol table")?;
            match size.parse::<u64>()? {
                0 => elf::function(&mut asm, name),
                n => {
                    asm.push_str(".data\n");
                    elf::object(&mut asm, name, n, n);
                    asm.push_str(".text\n");
                }
            }
        }
        stubs.link("stub_c", &asm, "libc.so", None)?;
        startup(&cc, target, &sources.join("musl"), out)?;
        elf::crtbegin(tc, target, &work, out, target.is_64_bit())?;
        musl::build_nonshared(tc, target, &work, out)?;
        unwind::build_from_source(
            &cc,
            target,
            &sources.join("libunwind"),
            &work,
            &out.join("libunwind.a"),
        )?;
        fs::remove_dir_all(work)?;
        crate::runtime_archive(
            tc,
            target,
            out,
            "personality",
            include_str!("rt/personality.rs"),
        )
    })
}

fn startup(cc: &clang::Clang, target: &Target, root: &Path, out: &Path) -> Result<()> {
    let arch = target.arch_family();
    let mut cmd = cc.compile_command(target, false)?;
    cmd.args(["-O2", "-fPIC", "-ffreestanding", "-fno-stack-protector"]);
    for dir in [
        "src/internal",
        "src/include",
        "include",
        "porting/linux/user/include",
    ] {
        cmd.arg("-I").arg(root.join(dir));
    }
    run(cmd
        .arg("-I")
        .arg(root.join("arch").join(arch))
        .arg("-c")
        .arg(root.join("crt/Scrt1.c"))
        .arg("-o")
        .arg(out.join("Scrt1.o")))?;
    for name in ["crti", "crtn"] {
        run(cc
            .assembler_command(target)
            .arg("-I")
            .arg(root.join("arch/generic"))
            .arg("-c")
            .arg(root.join("crt").join(arch).join(format!("{name}.s")))
            .arg("-o")
            .arg(out.join(format!("{name}.o"))))?;
    }
    Ok(())
}
