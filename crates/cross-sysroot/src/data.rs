//! The header data pack (C headers for Linux, macOS and mingw, plus the
//! libc++/libc++abi sources), built by `scripts/build-header-pack.py` from a
//! pinned zig release and published as a release asset. It is downloaded on
//! the first C or C++ build and unpacked into the cache.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::{cache, download};

/// The zig release the pack is built from.
pub const ZIG_VERSION: &str = "0.17.1";
/// sha256 of `cross-sysroot-data-<ZIG_VERSION>.tar.xz`.
pub const SHA256: &str = "4a1b077437646e1445c2d072f34bc487bc3bf5eea78e060699cc881f2a6aa646";
pub const URL: &str = "https://github.com/messense/cargo-portable/releases/download/data-0.17.1/cross-sysroot-data-0.17.1.tar.xz";

/// Return the unpacked pack directory. `$CARGO_PORTABLE_DATA` may name an
/// unpacked directory or a `.tar.xz` to use instead of downloading;
/// `$CARGO_PORTABLE_DATA_URL` overrides the download URL. A tarball or URL
/// given this way is not checked against the pinned hash.
pub fn dir() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("CARGO_PORTABLE_DATA").map(PathBuf::from) {
        if p.is_dir() {
            return Ok(p);
        }
        let data = fs::read(&p)
            .with_context(|| format!("failed to read CARGO_PORTABLE_DATA={}", p.display()))?;
        let hash = hex_sha256(&data);
        return cache::entry(&format!("data/{}", &hash[..16]), |out| unpack(&data, out));
    }
    let key = format!("data/zig-{ZIG_VERSION}-{}", &SHA256[..16]);
    cache::entry(&key, |out| {
        let (url, pinned) = match std::env::var("CARGO_PORTABLE_DATA_URL") {
            Ok(u) => (u, false),
            Err(_) => (URL.to_string(), true),
        };
        let data = download::fetch(&url).with_context(|| {
            format!("failed to download the C/C++ header pack; set CARGO_PORTABLE_DATA to a local copy of {URL}")
        })?;
        if pinned && hex_sha256(&data) != SHA256 {
            bail!("{url} does not match the expected sha256 {SHA256}");
        }
        unpack(&data, out)
    })
}

fn unpack(data: &[u8], out: &Path) -> Result<()> {
    let n = download::unpack_tar_xz(data, out, 0, |p| Some(p.to_path_buf()))?;
    if n == 0 || !out.join("VERSION").is_file() {
        bail!("the header pack is empty or malformed");
    }
    Ok(())
}

pub(crate) fn hex_sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The pack's identity, for cache keys of things built from it.
pub fn id(dir: &Path) -> String {
    fs::read_to_string(dir.join("VERSION"))
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}
