//! DragonFly uses upstream CRT sources and maps (see `dragonfly`).
//! FreeBSD, NetBSD and OpenBSD sysroots: stub shared libraries generated
//! from CABI release snapshots, plus `Scrt1.o` and `crtbeginS.o`.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::cabi::{self, Header};
use crate::elf::{self, Stubs};
use crate::target::{Bsd, Target};
use crate::toolchain::Toolchain;

mod crt;
mod dragonfly;
mod freebsd;
mod start;

/// The CABI database for `os`, empty for DragonFly which has none.
pub(crate) fn database(os: Bsd) -> &'static [u8] {
    static FREEBSD: &[u8] = include_bytes!("../data/freebsd.cabi");
    static NETBSD: &[u8] = include_bytes!("../data/netbsd.cabi");
    static OPENBSD: &[u8] = include_bytes!("../data/openbsd.cabi");
    match os {
        Bsd::FreeBsd => FREEBSD,
        Bsd::NetBsd => NETBSD,
        Bsd::OpenBsd => OPENBSD,
        Bsd::DragonFly => &[],
    }
}

fn family(os: Bsd) -> &'static str {
    match os {
        Bsd::FreeBsd => "freebsd",
        Bsd::NetBsd => "netbsd",
        Bsd::OpenBsd => "openbsd",
        Bsd::DragonFly => "dragonfly",
    }
}

/// The dynamic linker path executables for `os` request.
pub fn ldso(os: Bsd) -> &'static str {
    match os {
        Bsd::FreeBsd => "/libexec/ld-elf.so.1",
        Bsd::NetBsd => "/usr/libexec/ld.elf_so",
        Bsd::OpenBsd => "/usr/libexec/ld.so",
        Bsd::DragonFly => "/usr/libexec/ld-elf.so.2",
    }
}

/// FreeBSD shares the ARM hard-float snapshot; NetBSD's ARM exports differ.
fn abilists_target(target: &Target, os: Bsd) -> String {
    let arch = match target.arch() {
        "i686" | "i586" => "x86",
        "riscv64gc" => "riscv64",
        "armv6" | "armv7" if os == Bsd::FreeBsd => "arm",
        a => a,
    };
    let abi = match arch {
        "arm" | "armv6" | "armv7" | "powerpc" => "eabihf",
        "mipsel" => "eabi",
        _ => "none",
    };
    format!("{arch}-{}-{abi}", family(os))
}

fn select(target: &Target, os: Bsd) -> Result<(Header<'static>, String, [u64; 3])> {
    let header = Header::parse(database(os), family(os))?;
    let key = abilists_target(target, os);
    let (major, minor) = target.bsd_version().context("not a BSD target")?;
    let want = [u64::from(major), u64::from(minor), 0];
    let release = header
        .releases
        .iter()
        .copied()
        .rev()
        .find(|&r| r <= want && header.cell(&key, r).is_ok())
        .with_context(|| format!("{target} is older than every release available for `{key}`"))?;
    Ok((header, key, release))
}

/// Validate the Rust target without building linker stubs.
pub fn check_target(target: &Target) -> Result<()> {
    check_rust_version(target)?;
    check_native_target(target)
}

pub(crate) fn check_rust_version(target: &Target) -> Result<()> {
    if matches!(target.libc, crate::Libc::Bsd(Bsd::FreeBsd, ..14, _)) {
        bail!("{target} requires FreeBSD 14 or newer for __libc_start1 (FBSD_1.7)");
    }
    Ok(())
}

/// Validate a standalone native target, including FreeBSD 13 on amd64.
pub fn check_native_target(target: &Target) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    if os == Bsd::DragonFly {
        // Target::parse admits only the single release and architecture.
        return Ok(());
    }
    select(target, os).map(|_| ())
}

fn needs_script(name: &str, soname: &str) -> bool {
    name != "ld" && soname != format!("lib{name}.so")
}

fn prepare_stubs(
    os: Bsd,
    snapshot: &mut std::collections::BTreeMap<&str, cabi::Library<'_>>,
) -> Result<()> {
    let reserved: &[&str] = match os {
        Bsd::FreeBsd => {
            for (name, lib) in snapshot.iter_mut() {
                lib.exports.retain(|e| freebsd::expose(name, e));
            }
            &["libpthread.so"]
        }
        Bsd::OpenBsd => &["libc++abi.so"],
        _ => &[],
    };
    cabi::check_outputs(snapshot, needs_script, reserved)
}

fn stub(os: Bsd, name: &str, exports: &[cabi::Export<'_>], ptr64: bool) -> String {
    // Refer to Scrt1.o's definitions so they appear in the executable's dynsym.
    let refs: &[&str] = if os == Bsd::FreeBsd && name == "c" {
        &["__progname", "environ"]
    } else {
        &[]
    };
    cabi::stub_asm(exports, ptr64, refs)
}

/// Build a complete sysroot for a BSD `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    check_rust_version(target)?;
    build_native(tc, target, out)
}

pub(crate) fn build_native(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    if os == Bsd::DragonFly {
        return dragonfly::build(tc, target, out);
    }
    let (header, key, release) = select(target, os)?;
    let ws = elf::Workspace::new(tc, target, out)?;
    let work = ws.work();
    let db = header.inflate()?;
    let mut snapshot = db.snapshot(&key, release)?;
    prepare_stubs(os, &mut snapshot)?;
    let ptr64 = target.is_64_bit();

    let stubs = ws.stubs();
    let thr_soname = (os == Bsd::FreeBsd)
        .then(|| snapshot.get("thr").context("missing FreeBSD libthr"))
        .transpose()?
        .map(|l| l.soname);
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    for (name, lib) in snapshot {
        let soname = lib.soname;
        let asm = stub(os, name, &lib.exports, ptr64);
        jobs.push(stubs.stub_job(name, &lib, asm, format!("lib{name}.map"))?);
        if needs_script(name, soname) {
            elf::write_lib_script(out, name, soname)?;
        }
    }
    match os {
        // FreeBSD's libpthread is libthr.
        Bsd::FreeBsd => elf::write_input_script(out, "libpthread.so", thr_soname.unwrap())?,
        // OpenBSD has no librt or libdl: both are in libc.
        Bsd::OpenBsd => {
            for l in ["rt", "dl"] {
                crate::ar::write(&out.join(format!("lib{l}.a")), &[], crate::ar::Kind::Gnu)?;
            }
        }
        Bsd::NetBsd => {
            crate::ar::write(&out.join("libdl.a"), &[], crate::ar::Kind::Gnu)?;
        }
        Bsd::DragonFly => unreachable!(),
    }
    jobs.push(Box::new(|| build_nonshared(tc, target, os, work, out)));
    jobs.push(Box::new(|| build_unwinder(stubs, os)));
    jobs.push(Box::new(|| {
        crt::build_crt(tc, target, os, ptr64, work, out)
    }));
    ws.finish(jobs)
}

fn build_nonshared(
    tc: &Toolchain,
    target: &Target,
    os: Bsd,
    work: &Path,
    out: &Path,
) -> Result<()> {
    use crate::runtime;
    let mut members = vec![runtime::ATOMIC];
    if os == Bsd::FreeBsd && target.arch() == "aarch64" {
        members.push(runtime::CLEAR_CACHE);
    }
    // OpenBSD's cc links these from libcompiler_rt.a, as does rustc's
    // compiler_builtins, and its libc.so has no linker script to group
    // a libc_nonshared.a.
    let name = if os == Bsd::OpenBsd {
        members.push(runtime::EMUTLS);
        "libcompiler_rt.a"
    } else {
        "libc_nonshared.a"
    };
    // FreeBSD ARM uses the same TPIDRURO helper as Linux ARMv6+.
    let assembly = if os == Bsd::FreeBsd && matches!(target.arch(), "armv6" | "armv7") {
        crate::gnu_arch::ARM_NONSHARED
    } else {
        &[]
    };
    runtime::archive(
        tc,
        &target.triple,
        work,
        &out.join(name),
        &members,
        assembly,
    )
}

/// The unwinder library rustc links: `libgcc_s.so.1` on FreeBSD and NetBSD,
/// with GCC's symbol versions (FreeBSD's is LLVM libunwind with the same
/// ABI). OpenBSD's is `libc++abi.so`, which holds LLVM libunwind's
/// unversioned `_Unwind_*` functions but not `__gcc_personality_v0`.
fn build_unwinder(stubs: Stubs<'_>, os: Bsd) -> Result<()> {
    let target = stubs.target;
    let gcc_s = match target.arch() {
        "armv6" | "armv7" => crate::gnu_arch::GCC_S_ARM,
        _ => crate::target::GCC_S,
    };
    if os == Bsd::OpenBsd {
        let mut s = String::from(".text\n");
        for (n, _) in gcc_s.iter().filter(|(n, _)| n.starts_with("_Unwind_")) {
            elf::function(&mut s, n);
        }
        return stubs.link("cxxabi", &s, "libc++abi.so", None);
    }
    let mut symbols = gcc_s.to_vec();
    if os == Bsd::NetBsd && target.requires_mold() {
        // mold resolves weak references absent from the stub to zero instead
        // of leaving them for ld.elf_so. NetBSD's libgcc-std.ver.in puts
        // both hooks used by crtbegin in GCC_3.0.
        symbols.extend([
            ("__register_frame_info", "GCC_3.0"),
            ("__deregister_frame_info", "GCC_3.0"),
        ]);
    }
    stubs.gcc_stub(&symbols)
}

#[cfg(test)]
mod tests;
