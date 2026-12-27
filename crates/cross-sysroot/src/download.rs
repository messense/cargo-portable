//! Downloads: rust-mingw import libraries and the header data pack.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::env_vars;
use crate::toolchain::Toolchain;

pub(crate) fn configured_offline() -> Result<Option<bool>> {
    if let Some(config) = env_vars::DRIVER_CONFIG.get()
        && std::env::var_os(env_vars::CARGO_NET_OFFLINE).is_none()
    {
        return (config.offline)();
    }
    Ok(None)
}

pub(crate) fn offline() -> Result<bool> {
    Ok(configured_offline()?.unwrap_or_else(env_vars::is_offline))
}

/// An HTTP agent that honors the usual proxy environment variables and
/// verifies certificates with the OS trust store, so corporate CAs and
/// TLS-inspecting proxies work without extra setup.
pub fn http_agent() -> Result<ureq::Agent> {
    if offline()? {
        bail!("offline mode forbids downloads; rerun the fetch command online");
    }
    Ok(ureq::Agent::config_builder()
        .proxy(ureq::Proxy::try_from_env())
        // Bound stalls, not total transfer time for large packs or SDKs.
        .timeout_resolve(Some(Duration::from_secs(30)))
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .timeout_per_write(Some(Duration::from_secs(60)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into())
}

/// Fetch a URL into memory with [`http_agent`].
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let agent = http_agent().with_context(|| format!("cannot fetch {url}"))?;
    crate::reporter::status(format_args!("downloading {url}"));
    let mut body = agent
        .get(url)
        .call()
        .with_context(|| format!("failed to download {url}"))?
        .into_body();
    let mut buf = Vec::new();
    body.as_reader().read_to_end(&mut buf)?;
    Ok(buf)
}

/// Try `urls` in order, returning the first `(url, bytes)` that succeeds.
pub(crate) fn fetch_any(urls: &[String]) -> Result<(String, Vec<u8>)> {
    fetch_any_with(urls, fetch, |_, _| Ok(()))
}

/// Return the actual digest on mismatch so callers can identify the asset
/// and the source of its expected checksum in their diagnostics.
pub(crate) fn check_sha256(data: &[u8], expected: &str) -> Result<(), String> {
    let got = crate::data::hex_sha256(data);
    if got.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(got)
    }
}

pub(crate) fn verify_asset(
    asset: impl std::fmt::Display,
    data: &[u8],
    expected: &str,
) -> Result<()> {
    if let Err(got) = check_sha256(data, expected) {
        bail!("{asset} has sha256 {got}, expected {expected}");
    }
    Ok(())
}

/// Try `urls` in order until one succeeds and matches `expected_sha256` (when
/// `Some`). A checksum mismatch fails that mirror and falls back to the next.
pub(crate) fn fetch_any_verified(
    urls: &[String],
    expected_sha256: Option<&str>,
) -> Result<(String, Vec<u8>)> {
    let Some(pinned) = expected_sha256 else {
        return fetch_any(urls);
    };
    fetch_any_with(urls, fetch, |url, data| verify_asset(url, data, pinned))
}

fn fetch_any_with<F, V>(urls: &[String], mut get: F, mut verify: V) -> Result<(String, Vec<u8>)>
where
    F: FnMut(&str) -> Result<Vec<u8>>,
    V: FnMut(&str, &[u8]) -> Result<()>,
{
    if urls.is_empty() {
        bail!("no download URLs configured");
    }
    let mut errors = Vec::with_capacity(urls.len());
    for (idx, url) in urls.iter().enumerate() {
        let attempt = get(url).and_then(|data| {
            verify(url, &data)?;
            Ok(data)
        });
        match attempt {
            Ok(data) => return Ok((url.clone(), data)),
            Err(err) => {
                if idx + 1 < urls.len() {
                    crate::reporter::status(format_args!(
                        "mirror failed ({url}): {err:#}; trying next mirror"
                    ));
                }
                errors.push(format!("{url}: {err:#}"));
            }
        }
    }
    bail!(
        "all {} download URL(s) failed:\n  - {}",
        errors.len(),
        errors.join("\n  - ")
    );
}

/// Unpack a `.tar.xz`, keeping entries whose path (after `strip` leading
/// components) passes `keep`, which may rename them.
pub(crate) fn unpack_tar_xz(
    data: &[u8],
    out: &Path,
    strip: usize,
    keep: impl Fn(&Path) -> Option<std::path::PathBuf>,
) -> Result<usize> {
    unpack_tar(lzma_rust2::XzReader::new(data, false), out, strip, keep)
}

/// Extract only regular files, ignoring links even on hosts that support them.
pub(crate) fn unpack_tar(
    reader: impl Read,
    out: &Path,
    strip: usize,
    keep: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<usize> {
    let mut archive = tar::Archive::new(reader);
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
pub(crate) fn mingw_sources(triple: &str) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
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
pub(crate) fn mingw_libs(tc: &Toolchain, triple: &str, out: &Path) -> Result<()> {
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
    crate::toolchain::run(tc.lld("link").current_dir(out).args([
        "/lib",
        machine,
        "/def:memory.def",
        "/out:memory.lib",
    ]))?;
    crate::toolchain::run(tc.lld("link").current_dir(out).args([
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

/// Fetch a dist artifact and check it against the `.sha256` file published
/// next to it.
pub fn fetch_checked(url: &str) -> Result<Vec<u8>> {
    let data = fetch(url)?;
    let sums = String::from_utf8(fetch(&format!("{url}.sha256"))?)?;
    let want = sums.split_whitespace().next().unwrap_or_default();
    if let Err(got) = check_sha256(&data, want) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::thread;

    fn spawn_http_server(status: &'static str, body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}/part.tar.xz"), handle)
    }

    #[test]
    fn fetch_any_with_tries_in_order_and_stops_on_first_valid() {
        let urls = vec![
            "https://m1.example/a".to_string(),
            "https://m2.example/a".to_string(),
            "https://m3.example/a".to_string(),
        ];
        let mut seen = Vec::new();
        let (won, data) = fetch_any_with(
            &urls,
            |u| {
                seen.push(u.to_string());
                if u.contains("m1") {
                    bail!("connection reset");
                }
                Ok(b"ok-bytes".to_vec())
            },
            |_, _| Ok(()),
        )
        .unwrap();
        assert_eq!(won, "https://m2.example/a");
        assert_eq!(data, b"ok-bytes");
        assert_eq!(seen, vec!["https://m1.example/a", "https://m2.example/a"]);
    }

    #[test]
    fn fetch_any_with_falls_back_on_verification_failure() {
        let urls = vec![
            "https://corrupt.example/a".to_string(),
            "https://good.example/a".to_string(),
        ];
        let good = b"verified-payload".to_vec();
        let good_sha = crate::data::hex_sha256(&good);
        let (won, data) = fetch_any_with(
            &urls,
            |u| {
                if u.contains("corrupt") {
                    Ok(b"tampered".to_vec())
                } else {
                    Ok(good.clone())
                }
            },
            |u, bytes| verify_asset(u, bytes, &good_sha),
        )
        .unwrap();
        assert_eq!(won, "https://good.example/a");
        assert_eq!(data, good);
    }

    #[test]
    fn fetch_any_with_aggregates_errors_and_rejects_empty() {
        assert!(fetch_any_with(&[], |_| Ok(vec![]), |_, _| Ok(())).is_err());

        let urls = vec![
            "https://m1.example/a".to_string(),
            "https://m2.example/a".to_string(),
        ];
        let err = fetch_any_with(&urls, |u| bail!("boom from {u}"), |_, _| Ok(()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("all 2 download URL(s) failed"), "err={err}");
        assert!(err.contains("https://m1.example/a"), "err={err}");
        assert!(err.contains("https://m2.example/a"), "err={err}");
    }

    #[test]
    fn fetch_any_and_verified_http_fallback() {
        let good = b"real header pack bytes".to_vec();
        let good_sha = crate::data::hex_sha256(&good).to_uppercase();

        let (u1, h1) = spawn_http_server("503 Service Unavailable", b"down".to_vec());
        let (u2, h2) = spawn_http_server("200 OK", b"corrupt payload".to_vec());
        let (u3, h3) = spawn_http_server("200 OK", good.clone());

        let (won, data) = fetch_any_verified(&[u1, u2, u3.clone()], Some(&good_sha)).unwrap();
        assert_eq!(won, u3);
        assert_eq!(data, good);
        h1.join().unwrap();
        h2.join().unwrap();
        h3.join().unwrap();

        // All mirrors bad checksum fails cleanly with the sha256 mismatch.
        let (b1, bh1) = spawn_http_server("200 OK", b"wrong-1".to_vec());
        let (b2, bh2) = spawn_http_server("200 OK", b"wrong-2".to_vec());
        let err = fetch_any_verified(&[b1.clone(), b2.clone()], Some(&good_sha))
            .unwrap_err()
            .to_string();
        assert!(err.contains(&b1), "err={err}");
        assert!(err.contains(&b2), "err={err}");
        assert!(err.contains(&good_sha), "err={err}");
        bh1.join().unwrap();
        bh2.join().unwrap();

        // Unverified fetch_any skips HTTP errors and returns first 200 payload.
        let (f1, fh1) = spawn_http_server("404 Not Found", b"nope".to_vec());
        let (f2, fh2) = spawn_http_server("200 OK", b"custom-pack".to_vec());
        let (won, data) = fetch_any(&[f1, f2.clone()]).unwrap();
        assert_eq!(won, f2);
        assert_eq!(data, b"custom-pack");
        fh1.join().unwrap();
        fh2.join().unwrap();
    }
}
