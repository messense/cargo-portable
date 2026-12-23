//! Stand-ins for libraries that gcc-style links name but a target supplies
//! elsewhere.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::cache;

/// A search directory where `-l<name>` finds the given archive, or an empty
/// one if the link already has the library's code. The request can then stay on
/// the command line, where only the linker can tell it from an option's value.
pub fn stub_libs(libs: &[(&str, Option<&Path>)]) -> Result<PathBuf> {
    stub_libs_in(&cache::root()?, libs)
}

/// Use the cache selected when the wrapper was exported.
pub fn stub_libs_in(root: &Path, libs: &[(&str, Option<&Path>)]) -> Result<PathBuf> {
    let mut files = Vec::new();
    for &(name, archive) in libs {
        let contents = match archive {
            None => object::archive::MAGIC.to_vec(),
            Some(path) => {
                let bytes =
                    fs::read(path).with_context(|| format!("reading {}", path.display()))?;
                if bytes.starts_with(&object::archive::MAGIC) {
                    // Self-contained archives need no linker-script path quoting.
                    bytes
                } else {
                    // Thin archives and linker scripts can refer to files relative
                    // to their original location. Let the linker open them there.
                    let path = path.to_str().context("library path must be UTF-8")?;
                    ensure!(
                        !path.contains(['"', '\n']),
                        "unsupported character in library path: {path:?}"
                    );
                    format!("INPUT(\"{path}\")\n").into_bytes()
                }
            }
        };
        files.push((format!("lib{name}.a"), contents));
    }
    let parts = files
        .iter()
        .flat_map(|(name, contents)| [name.as_bytes(), contents.as_slice()]);
    let key = format!("stub-libs/{}", cache::hash_parts(parts));
    cache::checked_entry(
        root,
        &key,
        |_| Ok(()),
        |out| {
            for (name, contents) in &files {
                fs::write(out.join(name), contents)?;
            }
            Ok(())
        },
    )
}
