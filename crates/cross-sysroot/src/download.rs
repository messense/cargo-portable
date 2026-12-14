//! Downloads: rust-mingw import libraries and the header data pack.

use std::fs;
use std::io::Read;
use std::path::{Component, Path};

use anyhow::{Context, Result, bail};

use crate::toolchain::Toolchain;

/// Fetch a URL into memory, honoring the usual proxy environment variables.
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(ureq::Proxy::try_from_env())
        .build()
        .into();
    eprintln!("cargo-portable: downloading {url}");
    let mut body = agent
        .get(url)
        .call()
        .with_context(|| format!("failed to download {url}"))?
        .into_body();
    let mut buf = Vec::new();
    body.as_reader().read_to_end(&mut buf)?;
    Ok(buf)
}

/// Unpack a `.tar.xz`, keeping entries whose path (after `strip` leading
/// components) passes `keep`, which may rename them.
pub(crate) fn unpack_tar_xz(
    data: &[u8],
    out: &Path,
    strip: usize,
    keep: impl Fn(&Path) -> Option<std::path::PathBuf>,
) -> Result<usize> {
    let xz = lzma_rust2::XzReader::new(data, false);
    let mut archive = tar::Archive::new(xz);
    let mut n = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.into_owned();
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("refusing to unpack unsafe path {}", path.display());
        }
        let rel: std::path::PathBuf = path.components().skip(strip).collect();
        let Some(dest) = keep(&rel) else { continue };
        let dest = out.join(dest);
        fs::create_dir_all(dest.parent().unwrap())?;
        entry.unpack(&dest)?;
        n += 1;
    }
    Ok(n)
}

/// rustup does not offer `rust-mingw` on non-Windows hosts, so fetch the
/// import libraries and crt objects from the dist server for the active
/// toolchain. `$CARGO_PORTABLE_RUST_MINGW` may point at the tarball instead.
pub(crate) fn mingw_libs(tc: &Toolchain, triple: &str, out: &Path) -> Result<()> {
    let data = if let Some(p) = std::env::var_os("CARGO_PORTABLE_RUST_MINGW") {
        fs::read(&p).with_context(|| format!("failed to read {}", Path::new(&p).display()))?
    } else {
        fetch_rust_mingw(tc, triple)?
    };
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
        i686_crt_objects(triple, out)?;
    }
    Ok(())
}

/// The `crt2.o` and `dllcrt2.o` in Rust 1.100's i686-pc-windows-gnu
/// standard library are x86_64 objects; take them from 1.99's instead,
/// which matches the rust-mingw used for this target.
fn i686_crt_objects(triple: &str, out: &Path) -> Result<()> {
    let data = fetch_checked(&format!(
        "https://static.rust-lang.org/dist/rust-std-1.99.0-{triple}.tar.xz"
    ))?;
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

/// Fetch a dist artifact and check it against the `.sha256` file published
/// next to it.
fn fetch_checked(url: &str) -> Result<Vec<u8>> {
    let data = fetch(url)?;
    let sums = String::from_utf8(fetch(&format!("{url}.sha256"))?)?;
    let want = sums.split_whitespace().next().unwrap_or_default();
    let got = crate::data::hex_sha256(&data);
    if !want.eq_ignore_ascii_case(&got) {
        bail!("{url} has sha256 {got}, but {url}.sha256 says {want}");
    }
    Ok(data)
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
