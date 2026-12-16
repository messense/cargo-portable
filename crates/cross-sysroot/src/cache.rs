//! The cache directory. Each entry is built in a temporary directory under a
//! file lock and renamed into place, so concurrent builds (cargo runs many
//! linkers and build scripts at once) never see a half-written entry.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// `$CARGO_PORTABLE_CACHE_DIR`, or the platform cache dir + `cargo-portable`.
pub fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("CARGO_PORTABLE_CACHE_DIR") {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::cache_dir()
        .context("cannot determine the cache directory; set CARGO_PORTABLE_CACHE_DIR")?
        .join("cargo-portable"))
}

/// Return `root/<key>`, calling `build` to create it if it does not exist.
pub fn entry(key: &str, build: impl FnOnce(&Path) -> Result<()>) -> Result<PathBuf> {
    let root = root()?;
    let dir = root.join(key);
    if dir.is_dir() {
        return Ok(dir);
    }
    fs::create_dir_all(dir.parent().unwrap())?;
    let lock_path = sibling(&dir, ".lock");
    let lock = File::create(&lock_path)
        .with_context(|| format!("failed to create {}", lock_path.display()))?;
    lock.lock()?;
    if dir.is_dir() {
        return Ok(dir);
    }
    let tmp = sibling(&dir, &format!(".tmp{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    if let Err(e) = build(&tmp) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &dir)?;
    Ok(dir)
}

/// A short hex digest of `data`.
pub fn hash(data: &[u8]) -> String {
    hash_parts([data])
}

pub(crate) fn hash_parts<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part);
    }
    digest
        .finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `dir` with `suffix` appended (keys contain dots, so no `with_extension`).
fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut s = dir.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}
