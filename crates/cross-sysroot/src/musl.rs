//! musl sysroot. Static links use rustup's self-contained musl as is; this
//! adds what they lack: a `libc_nonshared.a` with the `__atomic_*` helpers,
//! and a stub `libc.so` for dynamic
//! links (cdylibs, and Rust built with `-C target-feature=-crt-static`). The
//! stub exports what rustup's `libc.a` defines, so it matches the musl that
//! rustup ships.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use object::{Object as _, ObjectSymbol as _, SymbolFlags, SymbolKind};

pub(crate) mod hexagon;
pub mod inventory;
mod source;

/// Standalone C target with a static-only, source-built runtime.
pub const HEXAGON: &str = "hexagon-unknown-linux-musl";

use crate::elf::{self, Stubs};
use crate::target::Target;
use crate::toolchain::Toolchain;
use crate::{ARM_SYNC_RT, ATOMIC_RT, ar, glibc};

const STACK_CHK_FAIL_LOCAL: &str = r#"#![no_std]
unsafe extern "C" {
    fn __stack_chk_fail() -> !;
}
core::arch::global_asm!(".hidden __stack_chk_fail_local");
#[unsafe(no_mangle)]
pub extern "C" fn __stack_chk_fail_local() -> ! {
    unsafe { __stack_chk_fail() }
}
"#;

/// musl's name for the architecture in its dynamic loader's path, and
/// Alpine's in the libc soname (`libc.musl-<arch>.so.1`), which auditwheel's
/// musllinux policy requires in place of musl's own unversioned `libc.so`.
fn arch_names(target: &Target) -> Result<(&'static str, &'static str)> {
    let a = target.arch();
    let hf = target.triple.ends_with("hf");
    Ok(match a {
        "x86_64" => ("x86_64", "x86_64"),
        "aarch64" => ("aarch64", "aarch64"),
        "aarch64_be" => ("aarch64_be", "aarch64_be"),
        "mips" => ("mips-sf", "mips-sf"),
        "mipsel" => ("mipsel-sf", "mipsel-sf"),
        "mips64" if target.triple == "mips64-openwrt-linux-musl" => ("mips64-sf", "mips64-sf"),
        "mips64" => ("mips64", "mips64"),
        "mips64el" => ("mips64el", "mips64el"),
        "riscv32gc" => ("riscv32", "riscv32"),
        "i686" | "i586" => ("i386", "x86"),
        "powerpc" if target.triple.ends_with("muslspe") => ("powerpc-sf", "ppcspe"),
        "powerpc" => ("powerpc", "ppc"),
        "powerpc64le" => ("powerpc64le", "ppc64le"),
        // No big-endian Alpine port. Use the musllinux spelling; upstream
        // musl resolves any libc.* dependency to the loader itself.
        "powerpc64" => ("powerpc64", "ppc64"),
        "riscv64gc" => ("riscv64", "riscv64"),
        "loongarch64" => ("loongarch64", "loongarch64"),
        "s390x" => ("s390x", "s390x"),
        _ if (a.starts_with("armv7") || a.starts_with("thumbv7")) && hf => ("armhf", "armv7"),
        _ if a.starts_with("arm") && hf => ("armhf", "armhf"),
        // Alpine has no soft-float ARM port; musl's loader accepts any
        // `libc.*` name as itself.
        _ if a.starts_with("arm") => ("arm", "arm"),
        _ => bail!("dynamic linking is not supported for `{}`", target.triple),
    })
}

/// The dynamic loader dynamically linked musl executables name, such as
/// `/lib/ld-musl-x86_64.so.1`.
pub fn ldso(target: &Target) -> Result<String> {
    Ok(format!("/lib/ld-musl-{}.so.1", arch_names(target)?.0))
}

/// The stub `libc.so`'s soname, such as `libc.musl-x86_64.so.1`.
fn soname(target: &Target) -> Result<String> {
    Ok(format!("libc.musl-{}.so.1", arch_names(target)?.1))
}

/// Build the musl sysroot for `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let work_dir = out.join("work");
    let work = work_dir.as_path();
    fs::create_dir_all(work)?;
    build_nonshared(tc, target, work, out)?;
    build_libc(tc, target, work, out)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// Even 64-bit targets need helpers for wide or misaligned atomics.
pub(crate) fn build_nonshared(
    tc: &Toolchain,
    target: &Target,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let arm = crate::target::arm_or_thumb(target.arch());
    let x86 = matches!(target.arch(), "i686" | "i586");
    let mut members = Vec::new();
    let mut add = |name: &str, src: &str| -> Result<()> {
        let obj = tc.compile_obj(&target.triple, src, work, name)?;
        members.push((format!("{name}.o"), fs::read(&obj)?));
        Ok(())
    };
    add("atomic", ATOMIC_RT)?;
    if x86 || matches!(target.arch(), "x86_64" | "aarch64") {
        add("long_double", include_str!("rt/long_double.rs"))?;
    }
    if arm {
        add("eh_personality", glibc::ARM_EH_PERSONALITY)?;
        add("arm_sync", ARM_SYNC_RT)?;
    }
    // i386's libunwind.a calls the hidden __stack_chk_fail_local, which
    // libc.a has but a shared libc cannot export. Static links still take
    // libc.a's, which comes first.
    if x86 {
        add("stack_chk_fail_local", STACK_CHK_FAIL_LOCAL)?;
    }
    ar::write(&out.join("libc_nonshared.a"), &members, ar::Kind::Gnu)
}

pub(crate) const SHA256: &str = "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4";

fn read_source(path: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let digest = crate::data::hex_sha256(&bytes);
    if digest != SHA256 {
        bail!(
            "unexpected SHA-256 {digest} for {}, expected {SHA256} for musl-1.2.5.tar.gz",
            path.display()
        );
    }
    Ok(bytes)
}

fn source_tarball() -> Result<Vec<u8>> {
    if let Some(path) = std::env::var_os(crate::env_vars::CARGO_PORTABLE_MUSL_SOURCE) {
        return read_source(Path::new(&path));
    }
    if crate::download::offline()? {
        bail!(
            "missing musl-1.2.5.tar.gz offline; set CARGO_PORTABLE_MUSL_SOURCE to a local copy or run `cargo portable prepare` online first"
        );
    }
    let (_, bytes) = crate::download::fetch_any_verified(
        &[
            "https://musl.libc.org/releases/musl-1.2.5.tar.gz".into(),
            "https://sources.buildroot.net/musl/musl-1.2.5.tar.gz".into(),
        ],
        Some(SHA256),
    )
    .context("set CARGO_PORTABLE_MUSL_SOURCE to a local musl-1.2.5.tar.gz")?;
    Ok(bytes)
}

fn cached_source() -> Result<PathBuf> {
    let dir = crate::cache::checked_entry(
        &crate::cache::root()?,
        "sources/musl-1.2.5",
        |dir| read_source(&dir.join("musl.tar.gz")).map(drop),
        |dir| Ok(fs::write(dir.join("musl.tar.gz"), source_tarball()?)?),
    )?;
    Ok(dir.join("musl.tar.gz"))
}

fn runtime_key(target: &Target) -> String {
    format!("musl-runtime/1.2.5-{}-{}", target.triple, crate::VERSION)
}

// Check local inputs before building std, but never require the tarball
// when either of the two derived caches already supplies the native objects.
pub(crate) fn preflight_source(target: &Target, sysroot_key: &str) -> Result<()> {
    let root = crate::cache::root()?;
    if !root.join(sysroot_key).is_dir() && !root.join(runtime_key(target)).is_dir() {
        cached_source()?;
    }
    Ok(())
}

fn build_runtime(key: &str, build: impl FnOnce(&Path, &Path) -> Result<()>) -> Result<PathBuf> {
    let runtime = crate::cache::entry(key, |dir| {
        let archive = fs::File::open(cached_source()?)?;
        tar::Archive::new(flate2::read::GzDecoder::new(archive)).unpack(dir)?;
        let src = dir.join("musl-1.2.5");
        let lib = dir.join("lib");
        fs::create_dir(&lib)?;
        build(&src, &lib)?;
        fs::remove_dir_all(src)?;
        Ok(())
    })?;
    Ok(runtime.join("lib"))
}

// build-std supplies Rust libraries but none of rustup's self-contained
// native objects. Build musl's archive and startup files with the same ABI
// as native dependencies, then generate the usual libc stub from the archive.
fn source_runtime(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let runtime = build_runtime(&runtime_key(target), |src, lib| {
        fs::copy(src.join("COPYRIGHT"), lib.join("musl.COPYRIGHT"))?;
        let cc = crate::clang::find_with_probe(target, Some(&tc.into()))?;
        source::build(target, &cc, src, lib)
    })?;
    for file in fs::read_dir(runtime)? {
        let file = file?;
        fs::copy(file.path(), out.join(file.file_name()))?;
    }
    Ok(())
}

/// A stub `libc.so` exporting every function and object rustup's `libc.a`
/// defines with default visibility (musl hides its internals).
fn build_libc(tc: &Toolchain, target: &Target, work: &Path, out: &Path) -> Result<()> {
    let stubs = Stubs {
        tc,
        target,
        work,
        out,
    };
    let mut libc_a = tc
        .target_libdir(&target.triple)
        .join("self-contained/libc.a");
    if tc.target_root.is_some() {
        source_runtime(tc, target, out)?;
        libc_a = out.join("libc.a");
        let gcc_s = if target.arch() == "thumbv7neon" {
            crate::gnu_arch::GCC_S_ARM
        } else {
            crate::target::GCC_S
        };
        stubs.gcc_stub(gcc_s)?;
        elf::crtbegin(tc, target, work, out, target.is_64_bit())?;
    }
    // name -> (is a function, size, weak); a strong definition wins.
    let mut syms: BTreeMap<String, (bool, u64, bool)> = BTreeMap::new();
    for (member, data) in
        ar::read(&libc_a).with_context(|| format!("reading {}", libc_a.display()))?
    {
        let obj = object::File::parse(data.as_slice())
            .with_context(|| format!("{}: member {member}", libc_a.display()))?;
        for s in obj.symbols() {
            let SymbolFlags::Elf { st_other, .. } = s.flags() else {
                continue;
            };
            let visibility = st_other & 3;
            if s.is_undefined()
                || s.is_local()
                || !matches!(
                    visibility,
                    object::elf::STV_DEFAULT | object::elf::STV_PROTECTED
                )
            {
                continue;
            }
            let def = (s.kind() == SymbolKind::Text, s.size(), s.is_weak());
            syms.entry(s.name()?.to_string())
                .and_modify(|e| {
                    if e.2 && !def.2 {
                        *e = def;
                    }
                })
                .or_insert(def);
        }
    }
    if !syms.contains_key("malloc") {
        bail!(
            "{} defines no malloc; is it musl's libc.a?",
            libc_a.display()
        );
    }
    let mut s = String::from(".text\n");
    for name in syms.iter().filter(|(_, d)| d.0).map(|(n, _)| n) {
        elf::function(&mut s, name);
    }
    s.push_str(".data\n");
    for (name, &(_, size, _)) in syms.iter().filter(|(_, d)| !d.0) {
        elf::object(&mut s, name, size, size);
    }
    let soname = soname(target)?;
    stubs.link("stub_c", &s, &soname, None)?;
    // `-lc` looks for libc.so.
    fs::write(out.join("libc.so"), format!("INPUT ( {soname} )\n"))?;
    Ok(())
}
