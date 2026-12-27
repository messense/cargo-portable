//! Common mechanics for building ELF sysroot stubs.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::Target;
use crate::target::DefaultLinker;
use crate::toolchain::{Toolchain, run};

pub(crate) type Job<'a> = Box<dyn FnOnce() -> Result<()> + Send + 'a>;

pub(crate) fn run_jobs(jobs: Vec<Job<'_>>) -> Result<()> {
    crate::parallel::try_map(jobs, |job| job()).map(|_| ())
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

pub(crate) fn write_input_script(out: &Path, file: &str, target: &str) -> Result<()> {
    fs::write(out.join(file), format!("INPUT ( {target} )\n"))?;
    Ok(())
}

pub(crate) fn write_group_script(out: &Path, file: &str, members: &str) -> Result<()> {
    fs::write(out.join(file), format!("GROUP ( {members} )\n"))?;
    Ok(())
}

pub(crate) fn write_lib_script(out: &Path, name: &str, soname: &str) -> Result<()> {
    let file = format!("lib{name}.so");
    if name == "c" {
        write_group_script(out, &file, &format!("{soname} libc_nonshared.a"))
    } else {
        write_input_script(out, &file, soname)
    }
}

/// Scratch `work/` directory and linker preflight for one ELF sysroot build.
pub(crate) struct Workspace<'a> {
    pub tc: &'a Toolchain,
    pub target: &'a Target,
    pub out: &'a Path,
    work: PathBuf,
}

impl<'a> Workspace<'a> {
    pub fn new(tc: &'a Toolchain, target: &'a Target, out: &'a Path) -> Result<Self> {
        check_linker(target)?;
        let work = out.join("work");
        fs::create_dir_all(&work)?;
        Ok(Self {
            tc,
            target,
            out,
            work,
        })
    }

    pub fn work(&self) -> &Path {
        &self.work
    }

    pub fn stubs(&self) -> Stubs<'_> {
        Stubs {
            tc: self.tc,
            target: self.target,
            work: &self.work,
            out: self.out,
        }
    }

    pub fn finish(&self, jobs: Vec<Job<'_>>) -> Result<()> {
        run_jobs(jobs)?;
        fs::remove_dir_all(&self.work)?;
        Ok(())
    }

    pub fn clean(&self) -> Result<()> {
        fs::remove_dir_all(&self.work)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Stubs<'a> {
    pub tc: &'a Toolchain,
    pub target: &'a Target,
    pub work: &'a Path,
    pub out: &'a Path,
}

impl<'a> Stubs<'a> {
    /// Use the same filtered exports for the version map as for the stub assembly.
    pub fn stub_job(
        self,
        name: &str,
        lib: &crate::cabi::Library<'a>,
        asm: String,
        map: String,
    ) -> Result<Job<'a>> {
        let script = crate::cabi::version_script(lib.exports.iter().filter_map(|e| e.version));
        let map = if script.is_empty() {
            None
        } else {
            fs::write(self.work.join(&map), script)?;
            Some(map)
        };
        let stem = format!("stub_{name}");
        let soname = lib.soname;
        Ok(Box::new(move || {
            self.link(&stem, &asm, soname, map.as_deref())
        }))
    }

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
        write_input_script(self.out, "libgcc_s.so", "libgcc_s.so.1")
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

/// NetBSD and Haiku's libgcc_s need explicit frame registration. Keep every
/// object's .eh_frame between crtbegin's marker and crtend's terminator.
pub(crate) fn frame_crt(
    tc: &Toolchain,
    target: &Target,
    work: &Path,
    out: &Path,
    ptr64: bool,
    dso: &str,
) -> Result<()> {
    let word = if ptr64 { ".quad" } else { ".long" };
    let src = format!(
        "{}core::arch::global_asm!({dso:?}, options(raw));\n",
        FRAME_CRTBEGIN.replace(".quad", word)
    );
    let obj = tc.compile_obj(&target.triple, &src, work, "crtbeginS")?;
    fs::copy(obj, out.join("crtbeginS.o"))?;
    let end = ".section .eh_frame,\"a\",%progbits\n.balign 4\n.long 0\n.section .note.GNU-stack,\"\",%progbits\n";
    let obj = tc.assemble(&target.triple, end, work, "crtendS")?;
    fs::copy(obj, out.join("crtendS.o"))?;
    Ok(())
}

const FRAME_CRTBEGIN: &str = r#"#![no_std]
// The weak references (null when libgcc_s is not linked) go through
// pointers in .data, since `#[linkage]` is unstable.
core::arch::global_asm!(
    ".section .eh_frame,\"a\",%progbits\n.globl __EH_FRAME_LIST__\n.hidden __EH_FRAME_LIST__\n__EH_FRAME_LIST__:\n\
     .weak __register_frame_info\n.weak __deregister_frame_info\n\
     .section .data.rel,\"aw\",%progbits\n.balign 8\n\
     .globl REGISTER, DEREGISTER\n.hidden REGISTER, DEREGISTER\n\
     REGISTER: .quad __register_frame_info\nDEREGISTER: .quad __deregister_frame_info\n.text",
    options(raw)
);
unsafe extern "C" {
    static __EH_FRAME_LIST__: u8;
    #[link_name = "REGISTER"] static __register_frame_info: Option<unsafe extern "C" fn(*const u8, *mut u8)>;
    #[link_name = "DEREGISTER"] static __deregister_frame_info: Option<unsafe extern "C" fn(*const u8) -> *mut u8>;
    #[cfg(not(target_os = "haiku"))] fn atexit(f: unsafe extern "C" fn()) -> i32;
    #[cfg(target_os = "haiku")] fn __cxa_finalize(handle: *const u8);
    #[cfg(target_os = "haiku")] static __dso_handle: u8;
}
static mut OBJECT: [usize; 8] = [0; 8];
unsafe extern "C" fn deregister() {
    #[cfg(target_os = "haiku")]
    unsafe { __cxa_finalize(&raw const __dso_handle); }
    unsafe { if let Some(f) = __deregister_frame_info { f(&raw const __EH_FRAME_LIST__); } }
}
unsafe extern "C" fn register() {
    unsafe {
        if let Some(f) = __register_frame_info {
            f(&raw const __EH_FRAME_LIST__, &raw mut OBJECT as *mut u8);
            #[cfg(not(target_os = "haiku"))]
            atexit(deregister);
        }
    }
}
#[unsafe(link_section = ".init_array.00000")]
#[used]
static INIT: unsafe extern "C" fn() = register;
#[cfg(target_os = "haiku")]
#[unsafe(link_section = ".fini_array.00000")]
#[used]
static FINI: unsafe extern "C" fn() = deregister;
"#;
