//! Offline binding of reviewed Rust distribution evidence to the installed files.

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::musl::inventory::Inventory;

/// Generated from an authenticated rust-std archive by scripts/rust-std-provenance.py.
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
        for (value, len) in [
            (&self.rust_commit, 40),
            (&self.llvm_revision, 40),
            (&self.archive_sha256, 64),
        ] {
            ensure!(
                value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid rust-std revision or digest"
            );
        }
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
