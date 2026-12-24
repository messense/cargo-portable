//! Haiku R1/beta6, using the modern GCC ABI on both x86 architectures.

use std::fs;
use std::path::Path;

use anyhow::Result;

use crate::cabi::{self, Header};
use crate::elf::{self, Stubs};
use crate::{Target, Toolchain};

pub(crate) static ABI: &[u8] = include_bytes!("../data/haiku.cabi");

pub(crate) fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let ptr64 = target.arch() == "x86_64";
    let db = Header::parse(ABI, "haiku")?.inflate()?;
    let snapshot = db.snapshot(target.arch(), [0, 0, 0])?;
    cabi::check_outputs(&snapshot, |_, _| false, &["haiku.map"])?;

    let work = out.join("work");
    fs::create_dir_all(&work)?;
    let stubs = Stubs {
        tc,
        target,
        work: &work,
        out,
    };
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    for (name, lib) in snapshot {
        let stem = format!("stub_{name}");
        let soname = lib.soname;
        let asm = cabi::stub_asm(&lib.exports, ptr64, &[]);
        let script = cabi::version_script(lib.exports.iter().filter_map(|e| e.version));
        let map = if script.is_empty() {
            None
        } else {
            let file = format!("{stem}.map");
            fs::write(work.join(&file), script)?;
            Some(file)
        };
        jobs.push(Box::new(move || {
            stubs.link(&stem, &asm, soname, map.as_deref())
        }));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cabi::Kind;

    #[test]
    fn haiku_snapshots_cover_both_x86_architectures() -> Result<()> {
        let db = Header::parse(ABI, "haiku")?.inflate()?;
        for arch in ["i686", "x86_64"] {
            let libs = db.snapshot(arch, [0, 0, 0])?;
            for (name, soname) in [
                ("bsd", "libbsd.so"),
                ("gnu", "libgnu.so"),
                ("network", "libnetwork.so"),
                ("root", "libroot.so"),
            ] {
                assert_eq!(libs[name].soname, soname);
                assert!(!libs[name].exports.is_empty());
            }
            assert_eq!(
                libs["root"]
                    .exports
                    .iter()
                    .any(|e| e.name == "___tls_get_addr"),
                arch == "i686"
            );
            assert!(libs["root"].exports.iter().any(|e| {
                e.name == "pthread_sigmask" && e.version == Some("LIBROOT_1_ALPHA4") && e.default
            }));
            assert!(libs["bsd"].exports.iter().any(|e| {
                e.name == "wait4" && e.version == Some("LIBBSD_1_BETA3") && e.default
            }));
            assert!(
                libs["network"]
                    .exports
                    .iter()
                    .any(|e| e.name == "in6addr_any" && e.kind == Kind::Object(16))
            );
        }
        Ok(())
    }
}
