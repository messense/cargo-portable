//! The header data pack, built by `scripts/build-header-pack.py` from pinned
//! Zig and illumos releases and published as release assets, one per part: the C
//! headers of each OS, and the libc++/libc++abi sources. Parts are unpacked
//! into the cache on demand, from the binary when embedded or by download.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::{Target, cache, download};

#[cfg(feature = "embedded-headers")]
fn embedded(name: &str) -> Option<&'static [u8]> {
    static LINUX: &[u8] =
        include_bytes!(concat!(env!("CARGO_PORTABLE_HEADER_DIR"), "/linux.tar.xz"));
    static DARWIN: &[u8] =
        include_bytes!(concat!(env!("CARGO_PORTABLE_HEADER_DIR"), "/darwin.tar.xz"));
    match name {
        "linux" => Some(LINUX),
        "darwin" => Some(DARWIN),
        _ => None,
    }
}

/// The zig release the pack is built from.
pub const ZIG_VERSION: &str = "0.17.1";
/// UTC release date of the header pack, independent of the Zig version.
pub const PACK_VERSION: &str = "20261224";
/// Where `cross-sysroot-data-<PACK_VERSION>-<part>.tar.xz` are published.
pub const BASE_URL: &str =
    "https://github.com/messense/cargo-portable/releases/download/data-20261224";
/// Each part and the sha256 of its tarball.
pub const PARTS: &[(&str, &str)] = &[
    (
        "linux",
        "bab0fde75e3f73247725cec65f4c015906f071238e0e6164edd2b57b9e3fbced",
    ),
    (
        "darwin",
        "76758c5cf23591d76fdd5d6d3ef74837fa02354aac958352fc0b8948bb456867",
    ),
    (
        "windows",
        "a3d31537a0d935515b65f86d703e07f283a55fa502be1d5bdadef1b2b7e01e67",
    ),
    (
        "wasi",
        "0af14c58acc2fdea20b3d3b0a5e0c86ecd8e5e5157dc74b92134d9e1e464ef1a",
    ),
    (
        "freebsd",
        "e46c4db13e3149eedd86328708d0216fcde614d6495244695787b295ada81e3e",
    ),
    (
        "netbsd",
        "9d2d1ff564b292a93fc24030c9a3a0c8f7b41dacc5445341e2e8a0429ce7995a",
    ),
    (
        "openbsd",
        "807c68c99c422afb60b92131949642aea9153d3febb0b2cca30a785bea389e08",
    ),
    (
        "libcxx",
        "5643de98bcd5ddbf0b56eda1f3f5b5ba1ce985498160f677b777759c39527c77",
    ),
    (
        "libcxx18",
        "1d9286504abf5fcc43da608ae56d8a718fbfdfeda82a841cfecb61f396720921",
    ),
    (
        "illumos",
        "7aa741946a40518706873cedfac1241f298c695287369b72836dccd548e0bf39",
    ),
    (
        "haiku",
        "a31ed3c2415498ea1b3c3fff79bc681f8a68adc67186fe3a7e290542cfb48ed5",
    ),
    (
        "illumos-arm64",
        "ebe1c5f30e9db1703fc125291cd1f426459ab3399d44aa492e991d911b3e1161",
    ),
    (
        "ohos",
        "450c55df65b30d6a130c82400007476d131037c9494bfae3a6f3f71d069e761b",
    ),
    (
        "hurd",
        "7a62115acc8c608eea2ae6cc768787292931d7e4464bb308f676607e393e78d4",
    ),
    (
        "dragonfly",
        "77dc6ddf84bed5f085c568f62678592f320e2459160794cf5e6f151333e95bc6",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackPart {
    Linux,
    Darwin,
    Windows,
    Wasi,
    FreeBsd,
    NetBsd,
    OpenBsd,
    Libcxx,
    Libcxx18,
    Illumos,
    Haiku,
    IllumosArm64,
    Ohos,
    Hurd,
    DragonFly,
}

impl PackPart {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Darwin => "darwin",
            Self::Windows => "windows",
            Self::Wasi => "wasi",
            Self::FreeBsd => "freebsd",
            Self::NetBsd => "netbsd",
            Self::OpenBsd => "openbsd",
            Self::Libcxx => "libcxx",
            Self::Libcxx18 => "libcxx18",
            Self::Illumos => "illumos",
            Self::Haiku => "haiku",
            Self::IllumosArm64 => "illumos-arm64",
            Self::Ohos => "ohos",
            Self::Hurd => "hurd",
            Self::DragonFly => "dragonfly",
        }
    }
}

/// The tarball name of a part.
pub fn asset(part: &str) -> String {
    format!("cross-sysroot-data-{PACK_VERSION}-{part}.tar.xz")
}

pub(crate) fn header_part_for(target: &Target) -> Result<PathBuf> {
    let part = target
        .header_pack_part()
        .with_context(|| format!("{target} has no header pack part"))?;
    part_for(target, part.as_str())
}

pub(crate) fn part_for(target: &Target, name: &str) -> Result<PathBuf> {
    part(name).with_context(|| {
        let cxx = if name.starts_with("libcxx") { " --cxx" } else { "" };
        format!("cannot load `{name}` for {target}; run `cargo portable prepare --target {target}{cxx}` online")
    })
}

/// Return the unpacked directory of one part of the pack. Use an embedded
/// tarball when available unless a local directory or mirror is configured.
/// `$CARGO_PORTABLE_DATA_URL` sets one or more comma-separated mirror base
/// URLs to try in order instead of [`BASE_URL`].
/// Downloads are verified against the pinned SHA-256 by default even when
/// `$CARGO_PORTABLE_DATA_URL` is set; a checksum mismatch rejects that mirror
/// and falls back to the next URL. Set `$CARGO_PORTABLE_DATA_UNVERIFIED=1` to
/// opt out of checksum verification when hosting a custom pack.
/// `$CARGO_PORTABLE_DATA` may name a directory holding the part's tarball, or
/// holding the unpacked parts; local files given that way are not checked
/// against the pinned hash.
pub fn part(name: &str) -> Result<PathBuf> {
    let pinned = PARTS
        .iter()
        .find(|p| p.0 == name)
        .with_context(|| format!("the header pack has no part `{name}`"))?
        .1;
    if let Some(dir) = std::env::var_os(crate::env_vars::CARGO_PORTABLE_DATA).map(PathBuf::from) {
        if dir.join("parts").join(name).is_file() {
            return Ok(dir);
        }
        return local_archive(&dir, name, pinned);
    }
    let data_url = std::env::var(crate::env_vars::CARGO_PORTABLE_DATA_URL).ok();
    #[cfg(feature = "embedded-headers")]
    if let Some(data) = embedded(name)
        && data_url
            .as_deref()
            .is_none_or(|urls| urls.split(',').all(|url| url.trim().is_empty()))
    {
        let key = format!("data/{}", pinned_basename(name, pinned));
        return cache::entry(&key, |out| {
            anyhow::ensure!(
                download::check_sha256(data, pinned).is_ok(),
                "invalid embedded {}",
                asset(name)
            );
            unpack(data, name, out)
        });
    }
    let unverified = std::env::var(crate::env_vars::CARGO_PORTABLE_DATA_UNVERIFIED).ok();
    let plan = resolve_download_plan(data_url.as_deref(), unverified.as_deref(), name, pinned);
    cache::entry(&plan.cache_key, |out| {
        if download::offline()? {
            bail!(
                "missing {} offline; set CARGO_PORTABLE_DATA to a directory holding that file",
                asset(name)
            );
        }
        let (_url, data) =
            download::fetch_any_verified(&plan.urls, plan.expected_sha256.as_deref()).with_context(
                || {
                    format!(
                        "failed to download the C/C++ header pack; set CARGO_PORTABLE_DATA to a directory holding {}",
                        asset(name)
                    )
                },
            )?;
        unpack(&data, name, out)
    })
}

#[derive(Debug, PartialEq, Eq)]
struct DownloadPlan {
    urls: Vec<String>,
    expected_sha256: Option<String>,
    cache_key: String,
}

pub(crate) fn parse_base_urls(raw: Option<&str>, default: &str) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(raw) = raw {
        for entry in raw.split(',') {
            let trimmed = entry.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                urls.push(trimmed.to_string());
            }
        }
    }
    if urls.is_empty() {
        urls.push(default.trim_end_matches('/').to_string());
    }
    urls
}

fn resolve_download_plan(
    data_url: Option<&str>,
    unverified_env: Option<&str>,
    name: &str,
    pinned: &str,
) -> DownloadPlan {
    let filename = asset(name);
    let urls: Vec<String> = parse_base_urls(data_url, BASE_URL)
        .into_iter()
        .map(|base| format!("{base}/{filename}"))
        .collect();
    if crate::env_vars::parse_flag(unverified_env.map(std::ffi::OsStr::new)) {
        let cache_key = format!(
            "data/{PACK_VERSION}-{name}-unverified-{}",
            cache::hash(urls.join(",").as_bytes())
        );
        DownloadPlan {
            urls,
            expected_sha256: None,
            cache_key,
        }
    } else {
        DownloadPlan {
            urls,
            expected_sha256: Some(pinned.to_string()),
            cache_key: format!("data/{}", pinned_basename(name, pinned)),
        }
    }
}

fn pinned_basename(name: &str, pinned: &str) -> String {
    format!("{PACK_VERSION}-{name}-{}", &pinned[..16])
}

fn valid_hint(basename: &str, name: &str, pinned: &str) -> bool {
    basename == pinned_basename(name, pinned)
        || basename
            .strip_prefix(name)
            .and_then(|s| s.strip_prefix('-'))
            .is_some_and(|s| is_hex_len(s, 16))
}

fn local_archive(dir: &Path, name: &str, pinned: &str) -> Result<PathBuf> {
    let tarball = dir.join(asset(name));
    let index = cache::file_id(&tarball).map(|id| format!("data/local-v3-{id}"));
    // A hint can locate an existing extraction, never authorize a new one.
    if let Some(basename) = index.as_deref().and_then(cache::read_metadata::<String>)
        && valid_hint(&basename, name, pinned)
    {
        let path = cache::root()?.join("data").join(basename);
        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Ok(path);
        }
    }
    let data = fs::read(&tarball).with_context(|| {
        format!(
            "CARGO_PORTABLE_DATA={} holds neither {} nor an unpacked `{name}` part",
            dir.display(),
            asset(name)
        )
    })?;
    let hash = hex_sha256(&data);
    let basename = if hash == pinned {
        pinned_basename(name, pinned)
    } else {
        format!("{name}-{}", &hash[..16])
    };
    let path = cache::entry(&format!("data/{basename}"), |out| unpack(&data, name, out))?;
    if let Some(index) = index {
        cache::store_metadata(&index, &basename);
    }
    Ok(path)
}

fn unpack(data: &[u8], name: &str, out: &Path) -> Result<()> {
    download::unpack_tar_xz(data, out, 0, |p| Some(p.to_path_buf()))?;
    if !out.join("parts").join(name).is_file() {
        bail!("the `{name}` part of the header pack is empty or malformed");
    }
    Ok(())
}

/// Format raw digest bytes as lowercase hexadecimal without per-byte allocations.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

/// Whether `s` consists of exactly `len` ASCII hexadecimal digits.
pub fn is_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Stream a file through SHA-256 without reading the entire payload into memory.
pub fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

/// Return the lowercase SHA-256 digest of a file on disk.
pub fn hex_sha256_file(path: &Path) -> std::io::Result<String> {
    hash_file(path).map(|digest| hex_encode(&digest))
}

/// Return the lowercase SHA-256 digest used by release checksums and attestations.
pub fn hex_sha256(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}

/// A part's identity (the pack version on the first line of
/// `parts/<part>`), for cache keys of things built from it.
pub fn id(dir: &Path, part: &str) -> String {
    fs::read_to_string(dir.join("parts").join(part))
        .ok()
        .and_then(|v| v.lines().next().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hint_only_accepts_extraction_basenames_for_this_part() {
        let (name, pinned) = PARTS[0];
        let custom = format!("{name}-0123456789abcdef");
        assert!(valid_hint(&pinned_basename(name, pinned), name, pinned));
        assert!(valid_hint(&custom, name, pinned));
        for invalid in [
            format!("../{custom}"),
            format!("{custom}/.."),
            format!("{PACK_VERSION}-{custom}"),
            format!("{custom}0"),
            format!("{name}-0123456789abcdeg"),
            "other-0123456789abcdef".to_string(),
        ] {
            assert!(!valid_hint(&invalid, name, pinned), "{invalid}");
        }
    }

    #[test]
    fn parse_base_urls_handles_commas_whitespace_and_defaults() {
        assert_eq!(parse_base_urls(None, BASE_URL), vec![BASE_URL]);
        assert_eq!(parse_base_urls(Some(""), BASE_URL), vec![BASE_URL]);
        assert_eq!(parse_base_urls(Some(" , , \t "), BASE_URL), vec![BASE_URL]);
        assert_eq!(
            parse_base_urls(Some("https://mirror1.example/data/"), BASE_URL),
            vec!["https://mirror1.example/data"]
        );
        assert_eq!(
            parse_base_urls(
                Some(" https://mirror1.example/data/ , , https://mirror2.example/data/// , "),
                BASE_URL
            ),
            vec![
                "https://mirror1.example/data",
                "https://mirror2.example/data",
            ]
        );
    }

    #[test]
    fn allow_unverified_only_on_explicit_opt_out() {
        let (name, pinned) = PARTS[0];
        let checksum = |raw| resolve_download_plan(None, raw, name, pinned).expected_sha256;
        for truthy in ["1", " 1 ", "true", "TRUE", "yes", " Yes "] {
            assert_eq!(checksum(Some(truthy)), None, "{truthy:?}");
        }
        for falsy in [
            None,
            Some(""),
            Some("0"),
            Some("false"),
            Some("no"),
            Some("2"),
        ] {
            assert_eq!(checksum(falsy).as_deref(), Some(pinned), "{falsy:?}");
        }
    }

    #[test]
    fn download_plan_preserves_sha256_verification_for_mirrors_by_default() {
        let pinned = PARTS[0].1;
        let part_name = PARTS[0].0;
        let filename = asset(part_name);

        let plan = resolve_download_plan(
            Some("https://mirror1.example/data, https://mirror2.example/data/"),
            None,
            part_name,
            pinned,
        );
        assert_eq!(
            plan.urls,
            vec![
                format!("https://mirror1.example/data/{filename}"),
                format!("https://mirror2.example/data/{filename}"),
            ]
        );
        assert_eq!(plan.expected_sha256.as_deref(), Some(pinned));
        assert_eq!(
            plan.cache_key,
            format!("data/{PACK_VERSION}-{part_name}-{}", &pinned[..16])
        );
    }

    #[test]
    fn download_plan_opt_out_disables_sha256_and_isolates_cache_key() {
        let pinned = PARTS[0].1;
        let part_name = PARTS[0].0;

        let verified =
            resolve_download_plan(Some("https://custom.example/data"), None, part_name, pinned);
        let unverified = resolve_download_plan(
            Some("https://custom.example/data"),
            Some("1"),
            part_name,
            pinned,
        );
        assert_eq!(unverified.expected_sha256, None);
        assert_ne!(unverified.cache_key, verified.cache_key);
        assert!(
            unverified.cache_key.contains("-unverified-"),
            "key={}",
            unverified.cache_key
        );
    }
}
