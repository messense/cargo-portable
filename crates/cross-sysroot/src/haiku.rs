//! Haiku R1/beta6, using the modern GCC ABI on both x86 architectures.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::elf::{self, Stubs};
use crate::{Target, Toolchain};

pub(crate) const SYMBOLS: &str = include_str!("../data/haiku.symbols");

pub(crate) fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let work = out.join("work");
    fs::create_dir_all(&work)?;
    let stubs = Stubs {
        tc,
        target,
        work: &work,
        out,
    };
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    for section in SYMBOLS.split("\n[").skip(1) {
        let (name, symbols) = section
            .split_once("]\n")
            .context("invalid haiku.symbols section")?;
        jobs.push(Box::new(move || library(stubs, name, symbols)));
    }
    // Haiku's gcc_s has the usual unwinder SONAME but no Linux version requirements.
    jobs.push(Box::new(move || {
        let mut asm = String::from(".text\n");
        for &(name, _) in crate::target::GCC_S {
            elf::function(&mut asm, name);
        }
        stubs.link("gcc_s", &asm, "libgcc_s.so.1", None)?;
        fs::write(out.join("libgcc_s.so"), "INPUT ( libgcc_s.so.1 )\n")?;
        Ok(())
    }));
    jobs.push(Box::new(|| {
        let ptr64 = target.arch() == "x86_64";
        elf::frame_crt(tc, target, &work, out, ptr64, &elf::dso_handle(ptr64))?;
        fs::write(
            out.join("haiku.map"),
            "{ global: _gSharedObjectHaikuABI; _gSharedObjectHaikuVersion; };\n",
        )?;
        for (name, src) in [("start_dyn", START), ("init_term_dyn", VERSION_GLUE)] {
            let obj = tc.compile_obj(&target.triple, src, &work, name)?;
            fs::copy(obj, out.join(format!("{name}.o")))?;
        }
        Ok(())
    }));
    jobs.push(Box::new(|| {
        let obj = tc.compile_obj(&target.triple, crate::ATOMIC_RT, &work, "atomic")?;
        crate::ar::write(
            &out.join("libc_nonshared.a"),
            &[("atomic.o".into(), fs::read(obj)?)],
            crate::ar::Kind::Gnu,
        )
    }));
    elf::run_jobs(jobs)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

fn library(stubs: Stubs<'_>, name: &str, symbols: &str) -> Result<()> {
    let mut asm = String::from(".text\n");
    let mut data = String::from(".data\n");
    let mut versions = BTreeSet::new();
    for line in symbols.lines() {
        let symbol = match line.split_once(':') {
            Some((arch, symbol)) if arch == stubs.target.arch() => symbol,
            Some(_) => continue,
            None => line,
        };
        if let Some((object, size)) = symbol.split_once(' ') {
            let size = size.parse()?;
            elf::object(&mut data, object, size, size);
        } else if let Some((func, version)) = symbol.split_once("@@") {
            versions.insert(version);
            elf::function(&mut asm, &format!("{func}_stub"));
            writeln!(asm, ".symver {func}_stub, {symbol}, remove")?;
        } else {
            elf::function(&mut asm, symbol);
        }
    }
    asm.push_str(&data);
    let map = format!("{name}.map");
    let script: String = versions.iter().map(|v| format!("{v} {{ }};\n")).collect();
    if !script.is_empty() {
        fs::write(stubs.work.join(&map), &script)?;
    }
    stubs.link(
        name,
        &asm,
        &format!("lib{name}.so"),
        (!script.is_empty()).then_some(&map),
    )
}

// src/system/glue/start_dyn.c: runtime_loader calls the entry as a C function.
const START: &str = r#"#![no_std]
unsafe extern "C" {
    static mut argv_save: *mut *mut u8;
    static mut __main_thread_id: i32;
    fn find_thread(name: *const u8) -> i32;
    fn main(argc: i32, argv: *mut *mut u8, env: *mut *mut u8) -> i32;
    fn exit(status: i32) -> !;
}
#[unsafe(no_mangle)] pub static __gHaikuStartupCode: bool = true;
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start(argc: i32, argv: *mut *mut u8, env: *mut *mut u8) -> ! {
    unsafe {
        argv_save = argv;
        __main_thread_id = find_thread(core::ptr::null());
        exit(main(argc, argv, env))
    }
}
"#;

// headers/config/HaikuVersion.h. The hybrid loader uses these dynamic
// symbols to select /boot/system/lib/x86 instead of the GCC 2 libraries.
const VERSION_GLUE: &str = r#"#![no_std]
#[unsafe(no_mangle)] pub static mut _gSharedObjectHaikuVersion: u32 = 0x00000a00;
#[unsafe(no_mangle)] pub static mut _gSharedObjectHaikuABI: u32 = 0x00040000;
"#;
