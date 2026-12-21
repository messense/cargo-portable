//! Universal2 (`aarch64` + `x86_64`) macOS binary merging.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Builds for both macOS architectures, then merges them with `fat-macho`.
pub const UNIVERSAL2: &str = "universal2-apple-darwin";

/// Merge each `aarch64-apple-darwin` executable, dylib and static library with
/// its `x86_64-apple-darwin` twin into the same relative path under
/// `universal2-apple-darwin`, returning the written output paths.
pub fn merge_universal2<P: AsRef<Path>>(artifacts: &[P]) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for f in artifacts.iter().map(AsRef::as_ref) {
        let ext = f.extension().and_then(|e| e.to_str());
        if !matches!(ext, None | Some("dylib" | "a")) || !f.is_file() {
            continue;
        }
        let Some(arm_dir) = f
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "aarch64-apple-darwin"))
        else {
            continue;
        };
        let rel = f.strip_prefix(arm_dir)?;
        let target_dir = arm_dir.parent().context("target dir")?;
        let x86 = target_dir.join("x86_64-apple-darwin").join(rel);
        let out = target_dir.join(UNIVERSAL2).join(rel);
        merge_universal2_pair(&x86, f, &out)?;
        written.push(out);
    }
    Ok(written)
}

/// Merge two macOS slices whose Cargo-generated filenames may differ.
pub fn merge_universal2_pair(x86: &Path, arm: &Path, out: &Path) -> Result<()> {
    let mut fat = fat_macho::FatWriter::new();
    fat.add_file(x86)?;
    fat.add_file(arm)?;
    std::fs::create_dir_all(out.parent().context("output dir")?)?;
    fat.write_to_file(out)?;
    Ok(())
}
