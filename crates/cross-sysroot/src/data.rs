//! The header data pack, built by `scripts/build-header-pack.py` from a
//! pinned zig release and published as release assets, one per part: the C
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
pub const PACK_VERSION: &str = "2026-12-19";
/// Where `cross-sysroot-data-<PACK_VERSION>-<part>.tar.xz` are published.
pub const BASE_URL: &str =
    "https://github.com/messense/cargo-portable/releases/download/data-2026-12-19";
/// Each part and the sha256 of its tarball.
pub const PARTS: &[(&str, &str)] = &[
    (
        "linux",
        "7de705e75640b1b1def49127916183f6cc940b54ca960cbe7467843e9d72987e",
    ),
    (
        "darwin",
        "0d5323812044f0eed92336df25a1be1194049e3e4fb86fdbf82c1e2c09f5e0a5",
    ),
    (
        "windows",
        "3b6b07c0b075bd75a7772d2c8baae60625a47cf2ce75de010908d48602c49946",
    ),
    (
        "wasi",
        "0e0880696b280c7e1088bcc5ad7e5ca8ded089677558c89dcb29308b912eb558",
    ),
    (
        "freebsd",
        "411d3824fad960093318fb25bd4643cb1ade3fcb6708d2f4634f8098753bcbb3",
    ),
    (
        "netbsd",
        "1ae7d603dbc587b493e452ea068fbc608caf9b9e7d86a56f9b3afce4e9ef46c8",
    ),
    (
        "openbsd",
        "940aad1b90f4d5aac8c9a6b7112ac72a63e3e5508a7915a222fa5cd72ee17e41",
    ),
    (
        "libcxx",
        "b2235921bacd1d49323938e3d2cbafde3e8dce981f5768cd11a81ad6fbc4703b",
    ),
    (
        "libcxx18",
        "b82b98667cc9ef77bcf4834a4b577820d43a01ed9273f95410e4152579b76cf6",
    ),
];

/// The tarball name of a part.
pub fn asset(part: &str) -> String {
    format!("cross-sysroot-data-{PACK_VERSION}-{part}.tar.xz")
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
    if let Some(dir) = std::env::var_os("CARGO_PORTABLE_DATA").map(PathBuf::from) {
        if dir.join("parts").join(name).is_file() {
            return Ok(dir);
        }
        return local_archive(&dir, name, pinned);
    }
    let data_url = std::env::var("CARGO_PORTABLE_DATA_URL").ok();
    #[cfg(feature = "embedded-headers")]
    if let Some(data) = embedded(name)
        && data_url
            .as_deref()
            .is_none_or(|urls| urls.split(',').all(|url| url.trim().is_empty()))
    {
        let key = format!("data/{}", pinned_basename(name, pinned));
        return cache::entry(&key, |out| {
            anyhow::ensure!(
                hex_sha256(data) == pinned,
                "invalid embedded {}",
                asset(name)
            );
            unpack(data, name, out)
        });
    }
    let unverified = std::env::var("CARGO_PORTABLE_DATA_UNVERIFIED").ok();
    let plan = resolve_download_plan(data_url.as_deref(), unverified.as_deref(), name, pinned);
    cache::entry(&plan.cache_key, |out| {
        if download::offline() {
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

fn allow_unverified(raw: Option<&str>) -> bool {
    raw.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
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
    if allow_unverified(unverified_env) {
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
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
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

/// Return the lowercase SHA-256 digest used by release checksums and attestations.
pub fn hex_sha256(data: &[u8]) -> String {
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
        for truthy in ["1", " 1 ", "true", "TRUE", "yes", "Yes"] {
            assert!(
                allow_unverified(Some(truthy)),
                "expected true for {truthy:?}"
            );
        }
        for falsy in [
            None,
            Some(""),
            Some("0"),
            Some("false"),
            Some("no"),
            Some("2"),
        ] {
            assert!(!allow_unverified(falsy), "expected false for {falsy:?}");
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
