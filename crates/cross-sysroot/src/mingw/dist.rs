//! MinGW runtime distribution archives and `rust-lld` import-library synthesis.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::download::{check_sha256, fetch, fetch_checked, offline, unpack_tar_xz};
use crate::env_vars;
use crate::toolchain::{self, Toolchain};

const LLVM_MINGW_URL: &str = "https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz";

fn local_archive(var: &str) -> Result<Option<PathBuf>> {
    let Some(path) = std::env::var_os(var).map(PathBuf::from) else {
        return Ok(None);
    };
    if !path.is_file() {
        bail!("{var}={} is not a file", path.display());
    }
    Ok(Some(path))
}

/// Resolve local imports and any separate startup objects without downloading.
pub(super) fn mingw_sources(triple: &str) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
    let libs = local_archive(env_vars::CARGO_PORTABLE_RUST_MINGW)?;
    if libs.is_none() && offline()? {
        if triple == "i686-pc-windows-gnullvm" {
            bail!(
                "missing i686 UCRT libraries offline; set CARGO_PORTABLE_RUST_MINGW to a local copy of {LLVM_MINGW_URL}"
            );
        }
        bail!(
            "rust-mingw for {triple} is missing offline; run `cargo portable prepare --target {triple}` online or set CARGO_PORTABLE_RUST_MINGW"
        );
    }
    let crt = if triple == "i686-pc-windows-gnu" {
        let crt = local_archive(env_vars::CARGO_PORTABLE_I686_RUST_STD)?;
        if crt.is_none() && offline()? {
            bail!(
                "missing CRT objects offline; set CARGO_PORTABLE_I686_RUST_STD to rust-std-1.99.0-{triple}.tar.xz or run `cargo portable prepare --target {triple}` online"
            );
        }
        crt
    } else {
        None
    };
    Ok((libs, crt))
}

/// rustup does not offer `rust-mingw` on non-Windows hosts, so fetch the
/// import libraries and crt objects from the dist server for the active
/// toolchain. `$CARGO_PORTABLE_RUST_MINGW` may point at the tarball instead.
pub(super) fn mingw_libs(tc: &Toolchain, triple: &str, out: &Path) -> Result<()> {
    let (libs, crt) = mingw_sources(triple)?;
    let data = if let Some(p) = libs {
        fs::read(&p).with_context(|| format!("failed to read {}", p.display()))?
    } else if triple == "i686-pc-windows-gnullvm" {
        fetch(LLVM_MINGW_URL)?
    } else {
        fetch_rust_mingw(tc, triple)?
    };
    if triple == "i686-pc-windows-gnullvm" {
        return i686_llvm_mingw(&data, out);
    }
    let prefix = Path::new("rust-mingw/lib/rustlib")
        .join(triple)
        .join("lib/self-contained");
    let n = unpack_tar_xz(&data, out, 1, |p| {
        p.strip_prefix(&prefix).ok().map(Path::to_path_buf)
    })?;
    if n == 0 {
        bail!("the rust-mingw tarball has no {} files", prefix.display());
    }
    if triple == "i686-pc-windows-gnu" {
        i686_crt_objects(triple, crt.as_deref(), out)?;
    }
    if triple.ends_with("-windows-gnu") {
        add_memory_import(tc, triple, out)?;
    }
    Ok(())
}

/// Rust publishes std but no rust-mingw for i686 gnullvm. Take both startup
/// objects from the same UCRT build as libmingw32: Rust's reference private
/// mingw-w64 symbols that change between releases.
fn i686_llvm_mingw(data: &[u8], out: &Path) -> Result<()> {
    const SHA256: &str = "7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be";
    if let Err(digest) = check_sha256(data, SHA256) {
        bail!("unexpected SHA-256 {digest} for {LLVM_MINGW_URL}");
    }
    // Never install host tools, DLL runtimes or a competing libc++.
    unpack_tar_xz(data, out, 1, |p| {
        let name = p.strip_prefix("i686-w64-mingw32/lib").ok()?.to_str()?;
        (matches!(name, "crt2.o" | "dllcrt2.o")
            || (name.starts_with("lib")
                && name.ends_with(".a")
                && !name.ends_with(".dll.a")
                && !name.starts_with("libc++")))
        .then(|| name.into())
    })?;
    Ok(())
}

/// Supplement rust-mingw's kernel32 archive with a lazy API-set import, not
/// an export of kernel32.dll. Only callers of VirtualAlloc2FromApp (such as
/// snmalloc) acquire the newer Windows requirement. Keep the entry from
/// mingw-w64's api-ms-win-core-memory-l1-1-6.def here so pure Rust builds
/// don't need the Windows header pack.
fn add_memory_import(tc: &Toolchain, triple: &str, out: &Path) -> Result<()> {
    let (machine, export) = if triple.starts_with("x86_64") {
        ("/machine:x64", "VirtualAlloc2FromApp")
    } else {
        (
            "/machine:x86",
            "_VirtualAlloc2FromApp@28==VirtualAlloc2FromApp",
        )
    };
    fs::write(
        out.join("memory.def"),
        format!("LIBRARY api-ms-win-core-memory-l1-1-6\nEXPORTS\n{export}\n"),
    )?;
    toolchain::run(tc.lld("link").current_dir(out).args([
        "/lib",
        machine,
        "/def:memory.def",
        "/out:memory.lib",
    ]))?;
    toolchain::run(tc.lld("link").current_dir(out).args([
        "/lib",
        machine,
        "/out:kernel32.lib",
        "libkernel32.a",
        "memory.lib",
    ]))?;
    fs::rename(out.join("kernel32.lib"), out.join("libkernel32.a"))?;
    fs::remove_file(out.join("memory.lib"))?;
    fs::remove_file(out.join("memory.def"))?;
    Ok(())
}

/// The `crt2.o` and `dllcrt2.o` in Rust 1.100's i686-pc-windows-gnu
/// standard library are x86_64 objects; take them from 1.99's instead,
/// which matches the rust-mingw used for this target.
fn i686_crt_objects(triple: &str, archive: Option<&Path>, out: &Path) -> Result<()> {
    let data = if let Some(path) = archive {
        fs::read(path).with_context(|| format!("failed to read {}", path.display()))?
    } else {
        fetch(&format!(
            "https://static.rust-lang.org/dist/rust-std-1.99.0-{triple}.tar.xz"
        ))?
    };
    const SHA256: &str = "8c3f4dd0743b8f092651fac16d00a64c6f06ea9420355099e0f52954cc1a61c2";
    if let Err(digest) = check_sha256(&data, SHA256) {
        bail!("unexpected SHA-256 {digest} for rust-std-1.99.0-{triple}.tar.xz");
    }
    let dir = Path::new(&format!(
        "rust-std-{triple}/lib/rustlib/{triple}/lib/self-contained"
    ))
    .to_path_buf();
    let n = unpack_tar_xz(&data, out, 1, |p| {
        let name = p.strip_prefix(&dir).ok()?;
        matches!(name.to_str()?, "crt2.o" | "dllcrt2.o").then(|| name.to_path_buf())
    })?;
    if n != 2 {
        bail!("rust-std 1.99.0 for {triple} has no crt2.o and dllcrt2.o");
    }
    Ok(())
}

fn fetch_rust_mingw(tc: &Toolchain, triple: &str) -> Result<Vec<u8>> {
    const DIST: &str = "https://static.rust-lang.org/dist";
    // Rust stopped building host tools for i686-pc-windows-gnu, and with
    // them its rust-mingw, after 1.99. The mingw-w64 and libgcc libraries in
    // it do not depend on the Rust release.
    if triple == "i686-pc-windows-gnu" {
        return fetch_checked(&format!("{DIST}/rust-mingw-1.99.0-{triple}.tar.xz"));
    }
    let release = &tc.release;
    let channel = if release.contains("nightly") {
        "nightly"
    } else if release.contains("beta") {
        "beta"
    } else {
        return fetch_checked(&format!("{DIST}/rust-mingw-{release}-{triple}.tar.xz"));
    };
    // Nightly and beta artifacts live under the date they were published,
    // which is usually the day after the commit date.
    let date = tc
        .commit_date
        .as_deref()
        .context("rustc reports no commit date")?;
    let mut last_err = None;
    for d in [next_day(date), Some(date.to_string())]
        .into_iter()
        .flatten()
    {
        match fetch_checked(&format!("{DIST}/{d}/rust-mingw-{channel}-{triple}.tar.xz")) {
            Ok(b) => return Ok(b),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap())
}

fn next_day(date: &str) -> Option<String> {
    let mut it = date.split('-').map(|x| x.parse::<u32>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let (y, m, d) = if d < days[(m - 1) as usize] {
        (y, m, d + 1)
    } else if m < 12 {
        (y, m + 1, 1)
    } else {
        (y + 1, 1, 1)
    };
    Some(format!("{y:04}-{m:02}-{d:02}"))
}
