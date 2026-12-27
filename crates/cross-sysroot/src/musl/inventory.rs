//! Offline measurements of Rust's installed self-contained Linux musl files.
//! These are candidate inputs, not verified sources or evidence of linkage.

use std::collections::BTreeMap;
use std::fs;

use anyhow::{Context, Result, ensure};
use object::{Object as _, ObjectSection as _, ObjectSymbol as _, SymbolKind};
use serde::Serialize;

use crate::{Libc, Target, ar, data::hex_sha256, toolchain::Probe};

/// Compiler metadata and files observed in one target library directory.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Inventory {
    pub target: String,
    pub rust_release: String,
    pub rust_commit: Option<String>,
    /// The compiler's LLVM version does not identify the runtime revision.
    pub rustc_llvm_version: Option<String>,
    /// Self-reported by libc.a. Does not identify downstream patches.
    pub musl_version: Option<String>,
    /// Keys are relative to the selected target's Rust library directory.
    pub materials: BTreeMap<String, Material>,
}

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Material {
    pub sha256: String,
    /// Conventional file role only. Custom toolchains may substitute files.
    pub role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Role {
    Libc,
    Startup,
    DsoFini,
    CrtBeginEnd,
    Unwinder,
    Nonshared,
    CompilerRt,
    Personality,
    LinkStub,
    StaticRuntime,
    /// A CRT archive that can supply both imports and static code.
    MixedRuntime,
    SharedRuntime,
    Unknown,
}

impl Role {
    pub(crate) fn runtime(name: &str) -> Self {
        match name {
            "libc.a" => Self::Libc,
            "crt1.o" | "Scrt1.o" | "rcrt1.o" | "crti.o" | "crtn.o" => Self::Startup,
            "crtbegin.o" | "crtbeginS.o" | "crtend.o" | "crtendS.o" => Self::CrtBeginEnd,
            "libunwind.a" => Self::Unwinder,
            _ => Self::Unknown,
        }
    }
}

/// Inspect installed files without preparing a sysroot or installing a target.
/// An absent directory is an error. An unreadable version inside an otherwise
/// readable archive leaves the version unknown and preserves its digest.
pub fn collect(probe: &Probe<'_>, target: &Target) -> Result<Inventory> {
    ensure!(
        target.libc == Libc::Musl && !target.triple.contains(['/', '\\', ':']),
        "expected a Linux musl target, got {target}"
    );
    let tc = probe.toolchain();
    let dir = tc.target_libdir(&target.triple).join("self-contained");
    let mut materials = BTreeMap::new();
    let mut musl_version = None;
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        ensure!(
            path.metadata()?.is_file(),
            "expected a runtime file at {}",
            path.display()
        );
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-UTF-8 runtime filename in {}", dir.display()))?;
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let role = Role::runtime(&name);
        if role == Role::Libc {
            musl_version = archive_version(&bytes);
        }
        materials.insert(
            format!("self-contained/{name}"),
            Material {
                sha256: hex_sha256(&bytes),
                role,
            },
        );
    }
    let versions = probe.versions()?;
    Ok(Inventory {
        target: target.triple.clone(),
        rust_release: tc.release.clone(),
        rust_commit: versions.commit.clone(),
        rustc_llvm_version: versions.llvm.clone(),
        musl_version,
        materials,
    })
}

// Member names and section placement vary with the build. Only trust a
// single, bounded ELF data definition, never arbitrary strings in the archive.
pub(crate) fn archive_version(bytes: &[u8]) -> Option<String> {
    let mut version = None;
    for (_, member) in ar::parse(bytes).ok()? {
        let file = object::File::parse(member.as_slice()).ok()?;
        if file.format() != object::BinaryFormat::Elf {
            return None;
        }
        for symbol in file.symbols() {
            if symbol.is_undefined() || symbol.name_bytes().ok()? != b"__libc_version" {
                continue;
            }
            if version.is_some() || symbol.kind() != SymbolKind::Data || !symbol.is_global() {
                return None;
            }
            let section = file.section_by_index(symbol.section_index()?).ok()?;
            let data = section.data_range(symbol.address(), symbol.size()).ok()??;
            let value = std::ffi::CStr::from_bytes_with_nul(data)
                .ok()?
                .to_str()
                .ok()?;
            semver::Version::parse(value).ok()?;
            version = Some(value.to_owned());
        }
    }
    version
}

#[cfg(test)]
mod tests;
