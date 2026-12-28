//! HTTP downloads, mirror fallback, checksum verification, and tar extraction.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::env_vars;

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
    let got = crate::digest::hex_sha256(data);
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
    keep: impl Fn(&Path) -> Option<PathBuf>,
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
        let rel: PathBuf = path.components().skip(strip).collect();
        let Some(dest) = keep(&rel) else { continue };
        let dest = out.join(dest);
        fs::create_dir_all(dest.parent().unwrap())?;
        entry.unpack(&dest)?;
        n += 1;
    }
    Ok(n)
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

#[cfg(test)]
mod tests;
