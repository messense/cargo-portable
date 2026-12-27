//! DragonFly 6.4.2: source stubs and startup files from scripts/dragonfly-pack.py.

use std::fs;
use std::path::Path;

use anyhow::Result;

use crate::{Bsd, Target, Toolchain, ar, clang, data, elf, toolchain::run, unwind};

pub(super) fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let src = data::part_for(target, target.pack_part())?.join("dragonfly");
    let cc = clang::find_with_probe(target, Some(&tc.into()))?;
    let work = out.join("work");
    fs::create_dir_all(&work)?;
    let stubs = elf::Stubs {
        tc,
        target,
        work: &work,
        out,
    };
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    // libpthread.so.0 is the stable link name, not the implementation SONAME
    // libthread_xu.so.2 in /usr/lib/thread. libkvm inherits lib/Makefile.inc.
    for (name, major) in [
        ("c", 8),
        ("m", 4),
        ("pthread", 0),
        ("rt", 0),
        ("util", 4),
        ("execinfo", 1),
        ("kvm", 3),
    ] {
        let soname = format!("lib{name}.so.{major}");
        super::write_link_script(out, name, &soname)?;
        let map = match name {
            "c" | "m" => {
                let file = format!("{name}.map");
                fs::copy(src.join(&file), work.join(&file))?;
                Some(file)
            }
            _ => None,
        };
        let asm = fs::read_to_string(src.join(format!("{name}.s")))?;
        jobs.push(Box::new(move || {
            stubs.link(&format!("stub_{name}"), &asm, &soname, map.as_deref())
        }));
    }
    // dlopen and friends live in libc; upstream's libdl is empty too.
    ar::write(&out.join("libdl.a"), &[], ar::Kind::Gnu)?;
    jobs.push(Box::new(|| {
        super::build_nonshared(tc, target, Bsd::DragonFly, &work, out)
    }));
    jobs.push(Box::new(|| {
        unwind::build(tc, &cc, target, &work, &out.join("libgcc_pic.a"))
    }));
    jobs.push(Box::new(|| {
        // crt1 defines environ and __progname and initializes TLS before
        // handing the executable's constructors to _rtld_call_init.
        let flags = cc.target_flags(target, None)?;
        for (file, obj) in [
            ("crt1.c", "Scrt1.o"),
            ("crti.S", "crti.o"),
            ("crtn.S", "crtn.o"),
        ] {
            run(cc
                .command()
                .args(&flags)
                .args(["-O2", "-fno-stack-protector", "-c"])
                .arg(src.join(file))
                .arg("-o")
                .arg(out.join(obj)))?;
        }
        let obj = tc.assemble(&target.triple, &elf::dso_handle(true), &work, "crtbeginS")?;
        fs::copy(obj, out.join("crtbeginS.o"))?;
        Ok(())
    }));
    elf::run_jobs(jobs)?;
    fs::remove_dir_all(work)?;
    Ok(())
}
