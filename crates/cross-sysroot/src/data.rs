//! The header data pack, built by `scripts/build-header-pack.py` from a
//! pinned zig release and published as release assets, one per part: the C
//! headers of each OS, and the libc++/libc++abi sources. A part is
//! downloaded on the first C or C++ build that needs it and unpacked into
//! the cache.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::{cache, download};

/// The zig release the pack is built from.
pub const ZIG_VERSION: &str = "0.17.1";
/// The zig release and a revision, bumped when the pack changes without a
/// new zig release.
pub const PACK_VERSION: &str = "0.17.1-2";
/// Where `cross-sysroot-data-<PACK_VERSION>-<part>.tar.xz` are published.
pub const BASE_URL: &str =
    "https://github.com/messense/cargo-portable/releases/download/data-0.17.1-2";
/// Each part and the sha256 of its tarball.
pub const PARTS: &[(&str, &str)] = &[
    (
        "linux",
        "bbbe4cdfc6b114305dae45ce78c7edbfbbffe5ffa106b2c6a8e52f4673ea06d4",
    ),
    (
        "darwin",
        "cb60f3154fb3b636f308e29f9a85feb1e19d6211a8600b51110781468bb3db12",
    ),
    (
        "windows",
        "0b0b21238b6aecace851dde70e7b634727c3df184153fda6f8722af750dce419",
    ),
    (
        "libcxx",
        "e2547e7513685c1fb20854db8543cfb420eaca9177025c7dbb38548a064ab1ee",
    ),
];

/// The tarball name of a part.
pub fn asset(part: &str) -> String {
    format!("cross-sysroot-data-{PACK_VERSION}-{part}.tar.xz")
}

/// Return the unpacked directory of one part of the pack. The tarball is
/// downloaded from `$CARGO_PORTABLE_DATA_URL` (a base URL) instead of
/// [`BASE_URL`] when that is set. `$CARGO_PORTABLE_DATA` may name a
/// directory holding the part's tarball, or holding the unpacked parts.
/// Tarballs given either way are not checked against the pinned hash.
pub fn part(name: &str) -> Result<PathBuf> {
    let pinned = PARTS
        .iter()
        .find(|p| p.0 == name)
        .with_context(|| format!("the header pack has no part `{name}`"))?
        .1;
    if let Some(dir) = std::env::var_os("CARGO_PORTABLE_DATA").map(PathBuf::from) {
        if dir.join("parts").join(name).is_file() {
            return Ok(dir);
        }
        let tarball = dir.join(asset(name));
        let data = fs::read(&tarball).with_context(|| {
            format!(
                "CARGO_PORTABLE_DATA={} holds neither {} nor an unpacked `{name}` part",
                dir.display(),
                asset(name)
            )
        })?;
        let hash = hex_sha256(&data);
        return cache::entry(&format!("data/{name}-{}", &hash[..16]), |out| {
            unpack(&data, name, out)
        });
    }
    let key = format!("data/{PACK_VERSION}-{name}-{}", &pinned[..16]);
    cache::entry(&key, |out| {
        let (base, check) = match std::env::var("CARGO_PORTABLE_DATA_URL") {
            Ok(u) => (u, false),
            Err(_) => (BASE_URL.to_string(), true),
        };
        let url = format!("{}/{}", base.trim_end_matches('/'), asset(name));
        let data = download::fetch(&url).with_context(|| {
            format!(
                "failed to download the C/C++ header pack; set CARGO_PORTABLE_DATA to a directory holding {}",
                asset(name)
            )
        })?;
        if check && hex_sha256(&data) != pinned {
            bail!("{url} does not match the expected sha256 {pinned}");
        }
        unpack(&data, name, out)
    })
}

fn unpack(data: &[u8], name: &str, out: &Path) -> Result<()> {
    download::unpack_tar_xz(data, out, 0, |p| Some(p.to_path_buf()))?;
    if !out.join("parts").join(name).is_file() {
        bail!("the `{name}` part of the header pack is empty or malformed");
    }
    Ok(())
}

pub(crate) fn hex_sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A part's identity (the pack version on the first line of
/// `parts/<part>`), for cache keys of things built from it.
pub fn id(dir: &Path, part: &str) -> String {
    fs::read_to_string(dir.join("parts").join(part))
        .ok()
        .and_then(|v| v.lines().next().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}
