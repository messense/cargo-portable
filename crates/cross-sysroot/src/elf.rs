//! Common mechanics for building ELF sysroot stubs.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::Target;
use crate::target::DefaultLinker;
use crate::toolchain::{Toolchain, run};

pub(crate) type Job<'a> = Box<dyn FnOnce() -> Result<()> + Send + 'a>;

pub(crate) fn run_jobs(jobs: Vec<Job<'_>>) -> Result<()> {
    std::thread::scope(|s| {
        let handles: Vec<_> = jobs.into_iter().map(|j| s.spawn(j)).collect();
        // Join even after an error so the scope doesn't discard a later panic payload.
        let mut result = Ok(());
        for handle in handles {
            let job = handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            result = result.and(job);
        }
        result
    })
}

pub(crate) fn check_linker(target: &Target) -> Result<()> {
    match target.default_linker() {
        DefaultLinker::Mold if crate::toolchain::which("mold").is_none() => {
            bail!("{target} requires mold; install mold on PATH");
        }
        DefaultLinker::Bfd(emulation) => {
            crate::toolchain::find_bfd(emulation).with_context(|| format!("{target}"))?;
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct Stubs<'a> {
    pub tc: &'a Toolchain,
    pub target: &'a Target,
    pub work: &'a Path,
    pub out: &'a Path,
}

impl Stubs<'_> {
    fn linker(&self) -> Result<Command> {
        Ok(match self.target.default_linker() {
            DefaultLinker::Mold => Command::new("mold"),
            DefaultLinker::Bfd(emulation) => {
                let mut cmd = Command::new(crate::toolchain::find_bfd(emulation)?);
                cmd.args(["-m", emulation, "-nostdlib"]);
                cmd
            }
            DefaultLinker::RustLld => {
                let mut cmd = self.tc.lld("gnu");
                if self.target.glibc().is_some() && self.target.arch() == "armeb" {
                    cmd.arg("--be8");
                }
                cmd
            }
        })
    }

    pub fn link(&self, name: &str, asm: &str, soname: &str, map: Option<&str>) -> Result<()> {
        let mut cmd = self.linker()?;
        let obj = self
            .tc
            .assemble(&self.target.triple, asm, self.work, name)?;
        cmd.args(["-shared", "-z", "noexecstack"]);
        if let Some(map) = map {
            cmd.arg("--version-script").arg(self.work.join(map));
        }
        run(cmd
            .args(["-soname", soname, "-o"])
            .arg(self.out.join(soname))
            .arg(obj))
    }

    pub fn gcc_stub(&self, symbols: &[(&str, &str)]) -> Result<()> {
        let mut s = String::from(".text\n");
        let mut versions = BTreeSet::new();
        for (n, v) in symbols {
            versions.insert(v);
            let _ = writeln!(
                s,
                ".globl {n}_s\n.type {n}_s, %function\n.symver {n}_s, {n}@@{v}, remove\n{n}_s: .long 0"
            );
        }
        let map: String = versions.iter().map(|v| format!("{v} {{ }};\n")).collect();
        fs::write(self.work.join("gcc_s.map"), map)?;
        self.link("gcc_s", &s, "libgcc_s.so.1", Some("gcc_s.map"))?;
        fs::write(self.out.join("libgcc_s.so"), "INPUT ( libgcc_s.so.1 )\n")?;
        Ok(())
    }
}

pub(crate) fn function(s: &mut String, name: &str) {
    let _ = writeln!(s, ".globl {name}\n.type {name}, %function\n{name}: .long 0");
}

pub(crate) fn object(s: &mut String, name: &str, size: u64, fill: u64) {
    let _ = writeln!(
        s,
        ".balign 8\n.globl {name}\n.type {name}, %object\n.size {name}, {size}\n{name}: .fill {fill}, 1, 0"
    );
}

pub(crate) fn dso_handle(ptr64: bool) -> String {
    let word = if ptr64 { ".quad" } else { ".long" };
    let size = if ptr64 { 8 } else { 4 };
    format!(
        ".data\n.balign {size}\n.globl __dso_handle\n.hidden __dso_handle\n.type __dso_handle, %object\n.size __dso_handle, {size}\n__dso_handle: {word} __dso_handle\n.section .note.GNU-stack,\"\",%progbits\n"
    )
}

pub(crate) fn crtbegin(
    tc: &Toolchain,
    target: &Target,
    work: &Path,
    out: &Path,
    ptr64: bool,
) -> Result<()> {
    let obj = tc.assemble(&target.triple, &dso_handle(ptr64), work, "crtbeginS")?;
    fs::copy(obj, out.join("crtbeginS.o"))?;
    Ok(())
}
