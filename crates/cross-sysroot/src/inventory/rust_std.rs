//! Offline binding of reviewed Rust distribution evidence to the installed files.

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::musl::inventory::Inventory;

/// Trusted distribution evidence for the libunwind tree in rust-src.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RustSrcProvenance {
    pub rust_commit: String,
    pub archive_sha256: String,
    pub llvm_revision: String,
    pub files: BTreeMap<String, String>,
}

fn check_ids(commit: &str, llvm: &str, sha256: &str) -> Result<()> {
    for (value, len) in [(commit, 40), (llvm, 40), (sha256, 64)] {
        ensure!(
            value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid Rust distribution revision or digest"
        );
    }
    Ok(())
}

impl RustSrcProvenance {
    pub(super) fn check(&self, commit: Option<&str>, dir: &std::path::Path) -> Result<()> {
        check_ids(&self.rust_commit, &self.llvm_revision, &self.archive_sha256)?;
        ensure!(
            commit == Some(&self.rust_commit),
            "rust-src compiler commit mismatch"
        );
        let files: BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dir.join("libunwind.sources.json"))?)?;
        ensure!(
            files.contains_key("src/libunwind.cpp") && files == self.files,
            "rust-src libunwind source mismatch"
        );
        let license = crate::data::hex_sha256(&std::fs::read(dir.join("libunwind.LICENSE"))?);
        ensure!(
            files.get("LICENSE.TXT") == Some(&license),
            "rust-src libunwind license mismatch"
        );
        Ok(())
    }
}

/// Distribution evidence for a prebuilt musl runtime in rust-std.
/// The caller must trust the manifest, including its recipe and LLVM revision.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RustStdProvenance {
    pub target: String,
    pub rust_commit: String,
    pub archive_sha256: String,
    pub llvm_revision: String,
    pub musl_version: String,
    /// Repository-relative path at `rust_commit`, including downstream patches.
    pub musl_recipe: String,
    pub files: BTreeMap<String, String>,
}

impl RustStdProvenance {
    pub(super) fn check(&self, installed: &Inventory) -> Result<()> {
        check_ids(&self.rust_commit, &self.llvm_revision, &self.archive_sha256)?;
        ensure!(
            self.target == installed.target
                && installed.rust_commit.as_ref() == Some(&self.rust_commit),
            "rust-std target or compiler commit mismatch"
        );
        ensure!(
            installed.musl_version.as_ref() == Some(&self.musl_version),
            "rust-std musl version missing or mismatched"
        );
        ensure!(
            self.musl_recipe
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))),
            "invalid musl recipe path"
        );
        ensure!(
            self.files.len() == installed.materials.len(),
            "rust-std file set mismatch"
        );
        for (path, file) in &installed.materials {
            ensure!(
                self.files.get(path) == Some(&file.sha256),
                "rust-std digest mismatch for {path}"
            );
        }
        Ok(())
    }
}
