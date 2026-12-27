//! Pure-Rust macOS SDK fetcher from Apple's public Software Update catalog.
//!
//! Discovers `CLTools_macOS*_SDK.pkg` packages in Apple's `.sucatalog` plist,
//! downloads a chosen (or latest) `.pkg`, extracts its `MacOSX*.sdk` payload
//! directly in pure Rust (`xar` -> `pbzx` -> `cpio`) with no external tools,
//! and caches the extracted SDK root under [`crate::cache`].

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::{GzDecoder, ZlibDecoder};

use crate::download::{self, http_agent};
use crate::{cache, darwin_sdk_version};

mod catalog;
mod cpio;
mod pbzx;
mod xar;
mod xml;

pub use catalog::{DEFAULT_CATALOG_URL, SdkPackage, list_catalog, parse_catalog};

/// Fetch, extract, and cache an official macOS SDK from Apple's catalog.
///
/// - When `version` is `None`, selects the newest full SDK package in the catalog.
/// - When `version` is `Some(v)` (e.g. `"15.4"`, `"15"`, or `"MacOSX15.4.sdk"`),
///   probes candidate packages via small HTTP range requests to find the newest
///   package matching `v` before downloading the full `.pkg`.
///
/// Returns the cached SDK root directory containing `SDKSettings.json`,
/// `usr/include`, and `System/Library/Frameworks`.
pub fn fetch(version: Option<&str>, catalog_url: Option<&str>) -> Result<PathBuf> {
    let catalog = catalog_url.unwrap_or(DEFAULT_CATALOG_URL);
    let packages = list_catalog(catalog)?;
    if packages.is_empty() {
        bail!("no macOS SDK packages found in catalog {catalog}");
    }

    let candidates = catalog::filter_full_sdk_candidates(&packages);
    let want = version.map(catalog::normalize_sdk_version);

    if let Some(ref want) = want {
        // Fast path: reuse an already-cached SDK matching the requested version.
        if let Ok(root) = cache::root() {
            for pkg in &candidates {
                let dir = root.join(cache_key(pkg));
                if dir.join("SDKSettings.json").is_file()
                    && let Ok(cached_ver) = darwin_sdk_version(&dir)
                    && catalog::sdk_version_matches(&cached_ver, want)
                {
                    return Ok(dir);
                }
            }
        }

        let agent = http_agent()?;
        for pkg in &candidates {
            match catalog::probe_sdk_version(&agent, &pkg.url) {
                Ok(Some(probed)) if catalog::sdk_version_matches(&probed, want) => {
                    return download_and_cache(pkg);
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        bail!("no macOS SDK matching version `{want}` found in catalog {catalog}");
    }

    // Latest SDK: pick the first candidate (newest PostDate, NMOS before LMOS).
    let mut last_err = None;
    for pkg in &candidates {
        match download_and_cache(pkg) {
            Ok(dir) => return Ok(dir),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no usable macOS SDK found in {catalog}")))
}

fn cache_key(pkg: &SdkPackage) -> String {
    format!("macos-sdk/{}-{}", pkg.package_name, pkg.hash_id)
}

fn download_and_cache(pkg: &SdkPackage) -> Result<PathBuf> {
    let key = cache_key(pkg);
    cache::entry(&key, |out| {
        let data = download::fetch(&pkg.url)
            .with_context(|| format!("failed to download macOS SDK package {}", pkg.url))?;
        crate::reporter::status(format_args!(
            "extracting {} ({:.1} MiB)",
            pkg.package_name,
            data.len() as f64 / (1024.0 * 1024.0)
        ));
        extract_pkg_sdk(&data, out)
            .with_context(|| format!("failed to extract macOS SDK from {}", pkg.url))
    })
}

/// Extract the `MacOSX*.sdk` tree from a macOS `.pkg` (`xar` + `pbzx` + `cpio`)
/// directly into `out` (stripping `Library/Developer/CommandLineTools/SDKs/MacOSX*.sdk/`).
pub fn extract_pkg_sdk(pkg: &[u8], out: &Path) -> Result<()> {
    let hdr = xar::parse_xar_header(pkg)?;
    let toc_xml = xar::decompress_xar_toc(pkg, &hdr)?;
    let payloads = xar::find_xar_payloads(&toc_xml)?;
    if payloads.is_empty() {
        bail!("XAR package contains no Payload entry");
    }

    // Prefer largest Payload first (handles product archives with small helper components).
    let mut ordered = payloads;
    ordered.sort_by_key(|p| std::cmp::Reverse(p.length));

    let mut last_err = None;
    for payload in ordered {
        let start = hdr
            .heap_offset
            .checked_add(usize::try_from(payload.offset).context("XAR offset overflow")?)
            .context("XAR payload start overflow")?;
        let len = usize::try_from(payload.length).context("XAR length overflow")?;
        let end = start.checked_add(len).context("XAR payload end overflow")?;
        let raw = pkg
            .get(start..end)
            .context("XAR Payload extends past end of .pkg")?;

        match extract_xar_payload_sdk(raw, &payload.encoding, out) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no valid macOS SDK payload found")))
}

fn extract_xar_payload_sdk(raw: &[u8], encoding: &str, out: &Path) -> Result<()> {
    let decoded_storage: Vec<u8>;
    let payload_bytes: &[u8] = if encoding.contains("gzip") {
        decoded_storage = read_all(GzDecoder::new(raw))?;
        &decoded_storage
    } else if encoding.contains("zlib") {
        decoded_storage = read_all(ZlibDecoder::new(raw))?;
        &decoded_storage
    } else if encoding.contains("xz") || encoding.contains("lzma") {
        decoded_storage = read_all(lzma_rust2::XzReader::new(raw, false))?;
        &decoded_storage
    } else {
        raw
    };

    let reader = pbzx::open_payload_reader(payload_bytes)?;
    cpio::extract_cpio_sdk(reader, out)
}

fn read_all(mut r: impl Read) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests;
