//! Online preparation and read-only lookup of Rust distribution evidence.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{Evidence, RustSrcProvenance, RustStdProvenance, verified};
use crate::{Libc, Target, Toolchain, cache, data::hex_sha256, download, musl, toolchain::Probe};

const RECIPE: &str = "src/ci/docker/scripts/musl-toolchain.sh";
const LLVM_REPO: &str = "https://github.com/rust-lang/llvm-project.git";

fn key(target: &Target, commit: &str) -> String {
    format!("provenance/v1-{commit}-{}", target.triple)
}

fn revision(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn cached(
    root: &Path,
    target: &Target,
    commit: Option<&str>,
) -> Result<Option<Evidence>> {
    let Some(commit) = commit.filter(|c| revision(c)) else {
        return Ok(None);
    };
    let key = key(target, commit);
    let dir = root.join(&key);
    if !dir.try_exists()? {
        return Ok(None);
    }
    ensure!(verified(&dir, key)?, "invalid provenance receipt");
    Ok(Some(serde_json::from_slice(&fs::read(
        dir.join("distribution.json"),
    )?)?))
}

/// Cache optional runtime evidence after preparing a target. Never fetch offline.
pub fn prepare_provenance(tc: &Toolchain, target: &Target) -> Result<()> {
    let triple = &target.triple;
    let (package, platform) = match target.libc {
        Libc::Glibc(_) if triple.contains("-vega-") => ("rust-src", "*"),
        Libc::Musl
            if triple != musl::HEXAGON
                && tc.target_root.is_none()
                && tc.target_libdir(triple).is_dir() =>
        {
            ("rust-std", triple.as_str())
        }
        _ => return Ok(()),
    };
    if download::offline()? {
        return Ok(());
    }
    ensure!(!triple.contains(['/', '\\', ':']), "invalid target triple");
    let probe = Probe::from(tc);
    let commit = probe
        .versions()?
        .commit
        .as_deref()
        .filter(|c| revision(c))
        .context("missing full rustc commit")?;
    let root = cache::root()?;
    let key = key(target, commit);
    if cached(&root, target, Some(commit))?.is_some() {
        return Ok(());
    }
    cache::entry(&key, |dir| {
        let manifest = tc
            .sysroot
            .join("lib/rustlib/multirust-channel-manifest.toml");
        let channel: toml::Table = toml::from_str(
            &fs::read_to_string(manifest).context("reading installed rustup channel manifest")?,
        )?;
        let dist = channel
            .get("pkg")
            .and_then(|p| p.get(package))
            .and_then(|p| p.get("target"))
            .and_then(|t| t.get(platform))
            .with_context(|| format!("missing {package} for {platform}"))?;
        let url = dist
            .get("xz_url")
            .and_then(|v| v.as_str())
            .filter(|s| {
                s.starts_with("https://static.rust-lang.org/dist/") && s.ends_with(".tar.xz")
            })
            .context("missing or unsupported Rust distribution URL")?;
        let digest = dist
            .get("xz_hash")
            .and_then(|v| v.as_str())
            .context("missing Rust archive digest")?;
        let llvm_revision = rust_tree_entry(commit, "src/llvm-project")?;
        if package == "rust-std" {
            rust_tree_entry(commit, RECIPE)?;
        }
        let (_, bytes) = download::fetch_any_verified(&[url.to_owned()], Some(digest))?;
        let base = url.trim_end_matches(".tar.xz").rsplit('/').next().unwrap();
        let files = archive_files(
            lzma_rust2::XzReader::new(bytes.as_slice(), false),
            base,
            platform,
            commit,
        )?;
        let evidence = if let Libc::Glibc(version) = target.libc {
            let src = RustSrcProvenance {
                rust_commit: commit.into(),
                archive_sha256: digest.into(),
                llvm_revision,
                files,
            };
            let sysroot = crate::glibc_key(tc, target, version)?;
            src.check(Some(commit), &root.join(sysroot))?;
            Evidence::Src(src)
        } else {
            let installed = musl::inventory::collect(&probe, target)?;
            let std = RustStdProvenance {
                target: triple.clone(),
                rust_commit: commit.into(),
                archive_sha256: digest.into(),
                llvm_revision,
                files,
                musl_recipe: RECIPE.into(),
                musl_version: installed
                    .musl_version
                    .clone()
                    .context("unknown installed musl version")?,
            };
            std.check(&installed)?;
            Evidence::Std(std)
        };
        fs::write(
            dir.join("distribution.json"),
            serde_json::to_vec(&evidence)?,
        )?;
        Ok(())
    })?;
    Ok(())
}

// Cache each immutable tree entry separately. Vega needs only the gitlink,
// and a failed recipe lookup must not invalidate a successful LLVM lookup.
fn rust_tree_entry(commit: &str, path: &str) -> Result<String> {
    let key = format!("provenance/rust-{commit}-{}", path.replace('/', "-"));
    let dir = cache::entry(&key, |dir| {
        let url =
            format!("https://api.github.com/repos/rust-lang/rust/contents/{path}?ref={commit}");
        // Only fall back on download failure, never on a conflicting response.
        let (entry, field) = match download::fetch(&url) {
            Ok(bytes) => {
                let entry: Value = serde_json::from_slice(&bytes)?;
                if path == RECIPE {
                    ensure!(entry["type"] == "file", "missing Rust musl recipe");
                } else {
                    ensure!(
                        entry["type"] == "submodule" && entry["submodule_git_url"] == LLVM_REPO,
                        "unexpected Rust LLVM submodule"
                    );
                }
                (entry, "sha")
            }
            Err(err) => {
                let url =
                    format!("https://rust.googlesource.com/rust/+/{commit}/{path}?format=JSON");
                let bytes = download::fetch(&url).with_context(|| {
                    format!("GitHub lookup failed: {err:#}; Gitiles fallback failed")
                })?;
                let json = bytes
                    .strip_prefix(b")]}'\n")
                    .context("invalid Gitiles response")?;
                let entry: Value = serde_json::from_slice(json)?;
                ensure!(entry["repo"] == "rust", "unexpected Gitiles repository");
                if path == RECIPE {
                    ensure!(
                        entry["revision"] == commit,
                        "unexpected musl recipe revision"
                    );
                    (entry, "id")
                } else {
                    ensure!(entry["url"] == LLVM_REPO, "unexpected Rust LLVM submodule");
                    (entry, "revision")
                }
            }
        };
        ensure!(entry["path"] == path, "unexpected Rust repository path");
        let sha = entry[field]
            .as_str()
            .filter(|s| revision(s))
            .with_context(|| format!("missing revision for {path}"))?;
        fs::write(dir.join("sha"), sha)?;
        Ok(())
    })?;
    ensure!(verified(&dir, key)?, "invalid Rust tree receipt for {path}");
    let sha = fs::read_to_string(dir.join("sha"))?;
    ensure!(revision(&sha), "invalid cached revision for {path}");
    Ok(sha)
}

fn archive_files(
    reader: impl Read,
    base: &str,
    platform: &str,
    commit: &str,
) -> Result<BTreeMap<String, String>> {
    let prefix = if platform == "*" {
        format!("{base}/rust-src/lib/rustlib/src/rust/src/llvm-project/libunwind/")
    } else {
        format!("{base}/rust-std-{platform}/lib/rustlib/{platform}/lib/self-contained/")
    };
    let commit_path = format!("{base}/git-commit-hash");
    let mut found = false;
    let mut files = BTreeMap::new();
    for entry in tar::Archive::new(reader).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let path = entry.path_bytes();
        let path = std::str::from_utf8(&path)?;
        if path == commit_path {
            ensure!(
                !found && entry.header().entry_type().is_file(),
                "invalid archive commit entry"
            );
            let mut value = String::new();
            entry.read_to_string(&mut value)?;
            ensure!(
                value.trim() == commit,
                "Rust archive compiler commit mismatch"
            );
            found = true;
        } else if let Some(name) = path.strip_prefix(&prefix) {
            ensure!(
                entry.header().entry_type().is_file() && !name.is_empty(),
                "unexpected runtime entry {path}"
            );
            let key = if platform == "*" {
                name.to_owned()
            } else {
                format!("self-contained/{name}")
            };
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            ensure!(
                files.insert(key, hex_sha256(&data)).is_none(),
                "duplicate runtime file"
            );
        }
    }
    ensure!(
        found && !files.is_empty(),
        "missing Rust commit or runtime files"
    );
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_requires_matching_commit_and_target_files() -> Result<()> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, data) in [
            ("dist/git-commit-hash", "commit\n"),
            (
                "dist/rust-std-t/lib/rustlib/t/lib/self-contained/libc.a",
                "runtime",
            ),
            ("dist/rust-std-t/lib/rustlib/t/lib/libc.a", "other"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            tar.append_data(&mut header, path, data.as_bytes())?;
        }
        let bytes = tar.into_inner()?;
        assert_eq!(
            archive_files(&bytes[..], "dist", "t", "commit")?,
            BTreeMap::from([("self-contained/libc.a".into(), hex_sha256(b"runtime"))])
        );
        assert!(archive_files(&bytes[..], "dist", "other", "commit").is_err());
        assert!(archive_files(&bytes[..], "dist", "t", "different").is_err());
        Ok(())
    }

    #[test]
    fn offline_collection_rechecks_cached_musl_evidence() -> Result<()> {
        let probe = Toolchain::probe_read_only()?;
        let target = Target::parse("x86_64-unknown-linux-musl")?;
        if probe
            .toolchain()
            .check_target_installed(&target.triple)
            .is_err()
        {
            return Ok(());
        }
        let installed = musl::inventory::collect(&probe, &target)?;
        let (Some(commit), Some(version)) = (installed.rust_commit, installed.musl_version) else {
            return Ok(());
        };
        let std = RustStdProvenance {
            target: target.triple.clone(),
            rust_commit: commit.clone(),
            musl_version: version,
            archive_sha256: "a".repeat(64),
            llvm_revision: "b".repeat(40),
            musl_recipe: RECIPE.into(),
            files: installed
                .materials
                .into_iter()
                .map(|(name, file)| (name, file.sha256))
                .collect(),
        };
        let export = |std| {
            let root = tempfile::tempdir()?;
            cache::checked_entry(
                root.path(),
                &key(&target, &commit),
                |_| Ok(()),
                |dir| {
                    fs::write(
                        dir.join("distribution.json"),
                        serde_json::to_vec(&Evidence::Std(std))?,
                    )?;
                    Ok(())
                },
            )?;
            super::super::collect_at(&probe, &target, root.path(), None)
        };
        let mut changed = export(std)?.rust_std.unwrap();
        changed
            .files
            .insert("self-contained/libc.a".into(), "0".repeat(64));
        assert!(
            export(changed)
                .unwrap_err()
                .to_string()
                .contains("digest mismatch")
        );
        Ok(())
    }
}
