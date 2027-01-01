//! glibc sysroot generator: versioned stub shared libraries from CABI snapshots,
//! plus `Scrt1.o`, `libc_nonshared.a` and a `libgcc_s.so.1` stub.
//! Only Vega needs Clang, for static libunwind.

mod hurd;
mod nonshared;
mod runtime;

#[doc(hidden)]
pub use runtime::{RUNTIME_LIBS, provision_runtime};

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::ar;
use crate::cabi::{self, Export, Header, Kind};
use crate::elf::{self, Stubs};
use crate::target::{DefaultLinker, GlibcVersion, GnuArch, Target, arm_or_thumb};
use crate::toolchain::Toolchain;

/// The Linux glibc CABI database, including big-endian PowerPC.
static LINUX: &[u8] = include_bytes!("../data/linux-gnu.cabi");

fn database(target: &Target) -> (&'static [u8], &'static str) {
    if target.is_hurd() {
        (hurd::ABI, "hurd-gnu")
    } else {
        (LINUX, "linux-gnu")
    }
}

pub(crate) fn abi_hash(target: &Target) -> Result<String> {
    target.gnu_arch()?;
    Ok(crate::cache::hash(database(target).0))
}

/// Whether `rust-lld` cannot link `target` and `mold` is required.
pub fn requires_mold(target: &Target) -> bool {
    target.requires_mold()
}

fn versions(header: &Header<'_>) -> Result<Vec<GlibcVersion>> {
    header
        .releases
        .iter()
        .map(|&[major, minor, patch]| {
            Ok(GlibcVersion::new(
                major.try_into()?,
                minor.try_into()?,
                patch.try_into()?,
            ))
        })
        .collect()
}

fn stub_asm(exports: &[Export<'_>], ptr64: bool) -> String {
    // Export Scrt1.o's `_IO_stdin_used` from the executable so glibc does
    // not assume the pre-2.1 `FILE` ABI on targets that still have it.
    let refs: &[&str] = if exports
        .iter()
        .any(|e| e.name == "_IO_stdin_" && matches!(e.kind, Kind::Object(_)))
    {
        &["_IO_stdin_used"]
    } else {
        &[]
    };
    cabi::stub_asm(exports, ptr64, refs)
}

pub(crate) const SANITIZER_GLIBC: GlibcVersion = GlibcVersion::new(2, 34, 0);

pub(crate) fn is_sanitizer(triple: &str) -> bool {
    crate::gnu_arch::X86_64.rust[1..].contains(&triple)
}

/// Symbol versions cannot express which sysconf selectors libc accepts.
pub fn sanitizer_warning(target: &Target) -> Option<String> {
    (target.glibc()? < SANITIZER_GLIBC && is_sanitizer(&target.triple)).then(|| {
        format!("{target}: Rust's prebuilt sanitizer runtime calls sysconf(_SC_SIGSTKSZ) and can abort at startup on glibc older than {SANITIZER_GLIBC}")
    })
}

/// Check the requested glibc against the embedded ABI and Rust's minimum.
pub fn check_version(target: &Target) -> Result<()> {
    selection(target, false).map(|_| ())
}

/// Validate a standalone C/C++ pin, which need not link Rust's standard library.
pub fn check_native_version(target: &Target) -> Result<()> {
    selection(target, true).map(|_| ())
}

/// First recorded default exports for symbols absent from the selected ABI.
/// Only used after a link failure, never to reject an archive before linking.
pub fn newer_exports<'a>(
    target: &Target,
    mut missing: BTreeSet<&'a str>,
) -> Result<BTreeMap<&'a str, GlibcVersion>> {
    let (header, selected) = selection(target, true)?;
    let arch = target.gnu_arch()?.abilists;
    let releases = versions(&header)?;
    let db = header.inflate()?;
    let mut found = BTreeMap::new();
    for version in releases {
        let release = [version.major, version.minor, version.patch].map(u64::from);
        if release < selected || missing.is_empty() {
            continue;
        }
        for lib in db.snapshot(arch, release)?.values() {
            for export in &lib.exports {
                if export.default
                    && let Some(name) = missing.take(export.name)
                    && release > selected
                {
                    found.insert(name, version);
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn selection(target: &Target, standalone: bool) -> Result<(Header<'static>, [u64; 3])> {
    let arch = target.gnu_arch()?;
    let want = target.glibc().context("not a glibc target")?;
    let legacy = standalone && target.triple == "x86_64-unknown-linux-gnu";
    let floor = if legacy {
        GlibcVersion::new(2, 12, 0)
    } else {
        arch.floor(&target.triple)
    };
    if want < floor {
        if legacy {
            bail!(
                "glibc {want} is older than {floor}, the oldest standalone ABI for {}",
                target.triple
            );
        }
        bail!(
            "glibc {want} is older than {}, the oldest the Rust standard library supports on {}",
            floor,
            target.triple
        );
    }
    let (data, family) = database(target);
    let header = Header::parse(data, family)?;
    let release = [want.major, want.minor, want.patch].map(u64::from);
    if !header.releases.contains(&release) {
        let list: Vec<_> = versions(&header)?
            .iter()
            .filter(|&&v| v >= floor)
            .map(ToString::to_string)
            .collect();
        bail!(
            "unknown glibc version {want}; known versions: {}",
            list.join(", ")
        );
    }
    header
        .cell(arch.abilists, release)
        .with_context(|| format!("unsupported glibc {want} for {}", target.triple))?;
    Ok((header, release))
}

/// Build a complete glibc sysroot for `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    build_selected(tc, target, out, selection(target, false)?)
}

pub(crate) fn build_selected(
    tc: &Toolchain,
    target: &Target,
    out: &Path,
    (header, release): (Header<'static>, [u64; 3]),
) -> Result<()> {
    // Instrumenting crtbeginS puts ASan redzones between constructor entries
    // and makes even a clean executable fail before main.
    let triple = target.native_triple();
    if triple != target.triple {
        tc.prepare_std(triple)?;
        let mut native = target.clone();
        native.triple = triple.to_owned();
        return build_selected(tc, &native, out, (header, release));
    }
    let arch = target.gnu_arch()?;
    let want = target.glibc().context("not a glibc target")?;
    elf::check_linker(target)?;
    let db = header.inflate()?;
    let mut libs = db.snapshot(arch.abilists, release)?;
    let hurd = target.is_hurd();

    for req in ["c", "m", "ld", "resolv"] {
        if !libs.contains_key(req) {
            bail!("missing glibc library {req}");
        }
    }
    if hurd {
        for req in ["pthread", "rt", "machuser", "hurduser"] {
            if !libs.contains_key(req) {
                bail!("missing Hurd library {req}");
            }
        }
    }

    let ws = elf::Workspace::new(tc, target, out)?;
    let work = ws.work();
    // i386 Hurd binaries request /lib/ld.so, a symlink to ld.so.1.
    let ldso_name = if arch.ldso == "/lib/ld.so" {
        "ld.so.1"
    } else {
        Path::new(arch.ldso).file_name().unwrap().to_str().unwrap()
    };
    // MIPS R6 shares the MIPS ABI snapshot with a NaN2008 loader soname.
    libs.get_mut("ld").unwrap().soname = ldso_name;
    cabi::check_outputs(&libs, |name, _| name != "ld", &[])?;
    // Everything below is independent; run the compiler and linker jobs in parallel.
    let libc_symbols = libs["c"]
        .exports
        .iter()
        .filter(|e| e.kind == Kind::Function)
        .map(|e| e.name)
        .collect();
    let stubs = ws.stubs();
    for name in ["pthread", "dl", "rt", "util"] {
        if !libs.contains_key(name) {
            // Merged into libc since 2.34, but rustc still passes -lpthread etc.
            ar::write(&out.join(format!("lib{name}.a")), &[], ar::Kind::Gnu)?;
        }
    }
    let mut jobs: Vec<elf::Job<'_>> = vec![];
    for (&name, lib) in &libs {
        let asm = stub_asm(&lib.exports, arch.ptr64);
        jobs.push(stubs.stub_job(name, lib, asm, format!("stub_{name}.map"))?);
        if name != "c" && name != "ld" {
            // `-l<name>` looks for lib<name>.so.
            elf::write_input_script(out, &format!("lib{name}.so"), lib.soname)?;
        }
    }
    let libc_soname = libs["c"].soname;
    let group = if hurd {
        format!(
            "{libc_soname} AS_NEEDED ( {} {} )",
            libs["machuser"].soname, libs["hurduser"].soname
        )
    } else {
        libc_soname.to_owned()
    };
    elf::write_group_script(
        out,
        "libc.so",
        &format!("{group} libc_nonshared.a AS_NEEDED ( {ldso_name} )"),
    )?;

    if target.triple.contains("-vega-") {
        jobs.push(Box::new(|| {
            let cc = crate::clang::find_with_probe(target, Some(&tc.into()))?;
            crate::unwind::build(tc, &cc, target, work, &out.join("libunwind.a"))
        }));
    } else {
        jobs.push(Box::new(|| build_gcc_s(stubs, arch)));
    }
    jobs.push(Box::new(|| build_crt(tc, target, arch, work, out)));
    let libc_symbols = &libc_symbols;
    jobs.push(Box::new(move || {
        build_nonshared(tc, target, arch, want, libc_symbols, work, out)
    }));

    ws.finish(jobs)
}

/// `libgcc_s.so.1` stub exporting the GCC unwinder ABI with GCC's symbol
/// versions. The real one is on every glibc system.
fn build_gcc_s(stubs: Stubs<'_>, arch: &GnuArch) -> Result<()> {
    // GCC kept the historical glibc versions of the DWARF registration API
    // on most Linux targets. ARM EHABI has no DWARF frame registry.
    let mut symbols = arch.gcc_s.to_vec();
    if arch.abilists.starts_with("mips")
        || matches!(
            arch.abilists,
            "powerpc64-linux-gnu" | "sparc-linux-gnu" | "sparc64-linux-gnu"
        )
    {
        symbols.push(("__clear_cache", "GCC_3.0"));
    }
    // Long double uses the x87 extended ABI on x86 and TFmode on these
    // other targets. s390x introduced its TFmode helpers one release later.
    match arch.abilists {
        "x86_64-linux-gnu"
        | "x86_64-linux-gnux32"
        | "x86-linux-gnu"
        | "i686-hurd-gnu"
        | "x86_64-hurd-gnu" => symbols.extend([
            ("__mulxc3", "GCC_4.0.0"),
            ("__divxc3", "GCC_4.0.0"),
            ("__powixf2", "GCC_4.0.0"),
        ]),
        // Compiler-rt supplies the IBM double-double complex operations on
        // 32-bit PowerPC, but its generic powitf2 requires native __int128.
        "powerpc-linux-gnueabihf" => symbols.push(("__powitf2", "GCC_4.1.0")),
        "aarch64-linux-gnu"
        | "aarch64_be-linux-gnu"
        | "loongarch64-linux-gnu"
        | "powerpc64-linux-gnu"
        | "powerpc64le-linux-gnu"
        | "sparc-linux-gnu"
        | "sparc64-linux-gnu"
        | "riscv64-linux-gnu"
        | "riscv32-linux-gnu"
        | "s390x-linux-gnu" => {
            let version = match arch.abilists {
                "s390x-linux-gnu" => "GCC_4.1.0",
                // GCC introduced 128-bit long double under a separate ABI on SPARC32.
                "sparc-linux-gnu" => "GCC_LDBL_4.0.0",
                _ => "GCC_4.0.0",
            };
            symbols.extend([
                ("__multc3", version),
                ("__divtc3", version),
                ("__powitf2", version),
            ]);
        }
        _ => {}
    }
    // Clang lowers IBM double-double arithmetic and integer conversions to libgcc calls.
    if matches!(
        arch.abilists,
        "powerpc64-linux-gnu" | "powerpc64le-linux-gnu"
    ) {
        symbols.extend([
            ("__gcc_qadd", "GCC_3.4.4"),
            ("__gcc_qsub", "GCC_3.4.4"),
            ("__gcc_qmul", "GCC_3.4.4"),
            ("__gcc_qdiv", "GCC_3.4.4"),
            ("__floatditf", "GCC_3.0"),
            ("__floatunditf", "GCC_4.2.0"),
            ("__fixtfdi", "GCC_3.0"),
            ("__fixunstfdi", "GCC_3.0"),
            ("__floattitf", "GCC_3.0"),
            ("__floatuntitf", "GCC_4.2.0"),
            ("__fixtfti", "GCC_3.0"),
            ("__fixunstfti", "GCC_3.0"),
        ]);
    }
    let frame_version = match arch.abilists {
        "arm-linux-gnueabi" | "armeb-linux-gnueabi" | "arm-linux-gnueabihf" => None,
        "x86_64-linux-gnu" | "x86_64-hurd-gnu" | "i686-hurd-gnu" => Some("GCC_3.0"),
        "s390x-linux-gnu" | "sparc64-linux-gnu" => Some("GLIBC_2.2"),
        _ => Some("GLIBC_2.0"),
    };
    if let Some(v) = frame_version {
        symbols.extend([
            ("__register_frame", v),
            ("__register_frame_info", v),
            ("__register_frame_info_bases", "GCC_3.0"),
            ("__register_frame_info_table", v),
            ("__register_frame_info_table_bases", "GCC_3.0"),
            ("__register_frame_table", v),
            ("__deregister_frame", v),
            ("__deregister_frame_info", v),
            ("__deregister_frame_info_bases", "GCC_3.0"),
        ]);
    }
    stubs.gcc_stub(&symbols)
}

/// Build the executable entry, the hidden `__dso_handle` used by both
/// executables and shared libraries, and the linker-specific CRT objects.
fn build_crt(
    tc: &Toolchain,
    target: &Target,
    arch: &GnuArch,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let obj = tc.compile_obj(
        &target.triple,
        include_str!("glibc/linux_entry.rs"),
        work,
        "Scrt1",
    )?;
    fs::copy(obj, out.join("Scrt1.o"))?;
    let fini = tc.compile_obj(
        &target.triple,
        include_str!("glibc/dso_fini.rs"),
        work,
        "dso_fini",
    )?;
    fs::copy(fini, out.join("dso_fini.o"))?;
    elf::crtbegin(tc, target, work, out, arch.ptr64)?;
    if target.default_linker() == DefaultLinker::RustLld {
        let lld = out.join("lld");
        fs::create_dir_all(&lld)?;
        // LLD uses these basenames to order the legacy section contributions.
        for (name, source) in [
            ("crtbeginS", include_str!("glibc/lld_begin.rs")),
            ("crtendS", include_str!("glibc/lld_end.rs")),
        ] {
            let obj = tc.compile_obj(&target.triple, source, work, &format!("lld_{name}"))?;
            fs::copy(obj, lld.join(format!("{name}.o")))?;
        }
    }
    Ok(())
}

/// `libc_nonshared.a`: the statically linked part of glibc, one archive member
/// per function so the linker only pulls in what is used. All of it is
/// hidden, like in glibc, so each shared object gets its own copy.
fn build_nonshared(
    tc: &Toolchain,
    target: &Target,
    arch: &GnuArch,
    want: GlibcVersion,
    libc: &BTreeSet<&str>,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let mut sources = nonshared::sources(arch, want, libc);

    // compiler-rt helpers that clang-built C calls and rustc's
    // compiler_builtins lacks.
    use crate::runtime::{self, Helper};
    let mut add = |helper: Helper| {
        sources.insert(helper.name.into(), helper.src.into());
    };
    add(runtime::ATOMIC);
    let a = target.arch();
    if matches!(a, "x86_64" | "i686" | "i586") {
        add(runtime::CPU_MODEL);
    } else if a.starts_with("aarch64") || arm_or_thumb(a) {
        add(runtime::CLEAR_CACHE);
    }
    // On 32-bit ARM, compiler_builtins' unwind tables name Rust's personality
    // routine, which C programs linked without std lack. Nothing unwinds
    // through those helpers, so a weak one that fails (_URC_FAILURE) is
    // enough; std's own definition wins in Rust programs.
    if arm_or_thumb(a) {
        add(runtime::ARM_EH);
        add(runtime::ARM_SYNC);
    }
    for (name, asm) in arch.nonshared_asm {
        sources.insert(
            name.to_string(),
            format!("#![no_std]\ncore::arch::global_asm!({asm:?}, options(raw));\n"),
        );
    }
    let objs = crate::parallel::try_map(sources.into_iter().collect(), |(name, src)| {
        tc.compile_obj(&target.triple, &src, work, &format!("ns_{name}"))
    })?;
    runtime::write(&out.join("libc_nonshared.a"), &objs)
}

/// A weak `rust_eh_personality` that fails (`_URC_FAILURE`), for 32-bit ARM
/// C programs linked without std, whose compiler_builtins unwind tables
/// name it. ARM code even on Thumb targets, like `__aeabi_read_tp`.
pub(crate) const ARM_EH_PERSONALITY: &str = "#![no_std]\ncore::arch::global_asm!(\".syntax unified\\n.arm\\n.weak rust_eh_personality\\n.hidden rust_eh_personality\\n.type rust_eh_personality,%function\\nrust_eh_personality:\\n  mov r0, #9\\n  bx lr\\n\", options(raw));\n";

/// The dynamic linker path executables for `target` request.
pub fn ldso(target: &Target) -> Result<&'static str> {
    Ok(target.gnu_arch()?.ldso)
}

/// Debian multiarch directories mostly follow the GNU ABI name, not Rust's ISA.
#[doc(hidden)]
pub fn multiarch(target: &Target) -> Result<&'static str> {
    Ok(match target.gnu_arch()?.abilists {
        "x86-linux-gnu" => "i386-linux-gnu",
        "powerpc-linux-gnueabihf" => "powerpc-linux-gnu",
        "powerpc64le-linux-gnu" if target.arch() == "powerpc64" => "powerpc64-linux-gnu",
        "mips-linux-gnueabihf" => "mips-linux-gnu",
        "mipsel-linux-gnueabihf" => "mipsel-linux-gnu",
        abi => abi,
    })
}

#[cfg(test)]
mod tests;
