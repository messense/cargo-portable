//! Clang JSON VFS overlays for glibc header pinning and case-insensitive Windows SDKs.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::{cache, data};

/// The pack guards these headers with #error, but __has_include only checks
/// whether a file exists. Redirect unavailable headers to a missing file in
/// the pack so different pins can share the unmodified headers.
pub(super) fn glibc_vfs_overlay(
    pack: &Path,
    version: crate::GlibcVersion,
    arch: &str,
) -> Result<Option<PathBuf>> {
    let inc = pack.join("include/generic-glibc");
    let mut roots = Vec::new();
    // Zig omits the NaN-2008 variants. The list of unimplemented libc
    // functions depends on the ABI, not the floating-point encoding.
    if arch.starts_with("mipsisa") {
        let abi = if arch.starts_with("mipsisa64") {
            "n64"
        } else {
            "o32"
        };
        roots.push(serde_json::json!({
            "type": "file", "name": inc.join(format!("gnu/stubs-{abi}_hard_2008.h")),
            "external-contents": inc.join(format!("gnu/stubs-{abi}_hard.h"))
        }));
    }
    // The 32-bit and ELFv1 stub lists match the ELFv2 list Zig keeps.
    if matches!(arch, "powerpc" | "powerpc64") {
        let header = if arch == "powerpc" {
            "stubs-32.h"
        } else {
            "stubs-64-v1.h"
        };
        let gnu = pack.join("include/powerpc-linux-gnu/gnu");
        roots.push(serde_json::json!({
            "type": "file", "name": gnu.join(header),
            "external-contents": gnu.join("stubs-64-v2.h")
        }));
    }
    // Zig keeps only the 64-bit SPARC generated stub and soname lists; the
    // 32-bit SPARC lists match them.
    if arch == "sparc" {
        let gnu = pack.join("include/sparc-linux-gnu/gnu");
        for (name, target) in [
            ("stubs-32.h", "stubs-64.h"),
            ("lib-names-32.h", "lib-names-64.h"),
        ] {
            roots.push(serde_json::json!({
                "type": "file", "name": gnu.join(name),
                "external-contents": gnu.join(target)
            }));
        }
    }
    for (minor, header) in [(28, "threads.h"), (32, "sys/single_threaded.h")] {
        if version < crate::GlibcVersion::new(2, minor, 0) {
            roots.push(serde_json::json!({
                "type": "file", "name": inc.join(header), "external-contents": inc.join(".missing")
            }));
        }
    }
    if roots.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_vec(&serde_json::json!({
        "version": 0, "roots": roots
    }))?;
    let key = format!("glibc/vfs-{}", cache::hash(&json));
    let dir = cache::entry(&key, |out| Ok(std::fs::write(out.join("vfs.json"), json)?))?;
    Ok(Some(dir.join("vfs.json")))
}

pub(super) fn windows_vfs_cache_key(pack: &Path, inc: &Path) -> String {
    format!(
        "windows/vfs-{}-{}",
        data::id(pack, "windows"),
        cache::hash(inc.as_os_str().as_encoded_bytes())
    )
}

/// Generate and cache a case-insensitive Clang JSON VFS overlay for MinGW
/// headers so mixed-case `#include <Windows.h>` works on case-sensitive hosts.
pub(super) fn windows_vfs_overlay(pack: &Path) -> Result<Option<PathBuf>> {
    let inc = pack.join("include").join("any-windows-any");
    if !inc.is_dir() {
        return Ok(None);
    }
    let inc = if inc.is_absolute() {
        inc
    } else {
        std::path::absolute(&inc)?
    };
    let key = windows_vfs_cache_key(pack, &inc);
    let dir = cache::entry(&key, |out| {
        let json = build_vfs_overlay(&[inc])?;
        Ok(std::fs::write(out.join("vfs.json"), json)?)
    })?;
    Ok(Some(dir.join("vfs.json")))
}

/// Clang and lld-link both need case-insensitive SDK lookups. Cache their
/// overlays separately so linking doesn't require the headers.
pub fn msvc_vfs_overlay(dirs: &[PathBuf]) -> Result<PathBuf> {
    let key = format!(
        "msvc/vfs-{}-{}",
        crate::VERSION,
        cache::hash(std::env::join_paths(dirs)?.as_encoded_bytes())
    );
    let dir = cache::entry(&key, |out| {
        Ok(std::fs::write(
            out.join("vfs.json"),
            build_vfs_overlay(dirs)?,
        )?)
    })?;
    Ok(dir.join("vfs.json"))
}

pub(super) fn build_vfs_overlay(roots: &[PathBuf]) -> Result<String> {
    let mut out = String::from("{\"version\":0,\"case-sensitive\":false,\"roots\":[");
    for (i, root) in roots.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_vfs_dir(&mut out, root, &root.to_string_lossy())?;
    }
    out.push_str("]}");
    Ok(out)
}

fn write_vfs_dir(out: &mut String, dir: &Path, name: &str) -> Result<()> {
    out.push_str("{\"type\":\"directory\",\"name\":");
    write_json_str(out, name);
    out.push_str(",\"contents\":[");

    let mut entries: Vec<(String, PathBuf, bool)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        let is_dir = if ft.is_dir() {
            true
        } else if ft.is_file() {
            false
        } else if ft.is_symlink() {
            if path.is_dir() {
                true
            } else if path.is_file() {
                false
            } else {
                continue;
            }
        } else {
            continue;
        };
        entries.push((
            entry.file_name().to_string_lossy().into_owned(),
            path,
            is_dir,
        ));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (i, (entry_name, path, is_dir)) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if *is_dir {
            write_vfs_dir(out, path, entry_name)?;
        } else {
            out.push_str("{\"type\":\"file\",\"name\":");
            write_json_str(out, entry_name);
            out.push_str(",\"external-contents\":");
            write_json_str(out, &path.to_string_lossy());
            out.push('}');
        }
    }
    out.push_str("]}");
    Ok(())
}

pub(super) fn write_json_str(out: &mut String, s: &str) {
    use std::fmt::Write;
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
