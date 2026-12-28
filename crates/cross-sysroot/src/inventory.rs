//! Read-only inventory of native runtime candidates. A cache receipt binds the
//! generator to local files, not to an upstream distribution or a final link.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

pub use crate::musl::inventory::Role;
use crate::{
    Libc, Target, VERSION, ar, cache, compiler_rt, digest::hex_sha256, musl, toolchain::Probe,
};

mod adapters;
mod distribution;
pub use distribution::prepare_provenance;
mod linked;
pub use linked::LinkedInput;
mod rust_std;
pub use rust_std::{RustSrcProvenance, RustStdProvenance};
mod sources;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Inventory {
    pub generator: &'static str,
    pub target: String,
    /// Requested compatibility floor, never a glibc source version.
    pub glibc_floor: Option<String>,
    pub rust_release: String,
    pub rust_commit: Option<String>,
    pub rustc_llvm_version: Option<String>,
    pub musl_version: Option<String>,
    /// Distribution evidence matched against every installed runtime file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rust_std: Option<RustStdProvenance>,
    /// Evidence matched to the source snapshot used to build Vega libunwind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rust_src: Option<RustSrcProvenance>,
    /// A prepared cache (receipt checked) or installed runtime was found.
    pub prepared: bool,
    /// Keys are provider-relative paths, independent of the cache location.
    pub materials: BTreeMap<String, Material>,
    /// Local inputs for matching link evidence. Never part of an export.
    #[serde(skip)]
    paths: BTreeMap<String, std::path::PathBuf>,
    /// Exact text keyed by SHA-256. Only present when available locally.
    pub notices: BTreeMap<String, String>,
    pub gaps: BTreeSet<String>,
    /// Files, or archive member ordinals, that a gap describes. Gaps without
    /// an entry concern the whole inventory.
    #[serde(skip)]
    gap_inputs: BTreeMap<String, BTreeSet<(String, Option<usize>)>>,
}

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Material {
    pub role: Role,
    pub sha256: String,
    /// Generated helper archives carry attribution on each member instead.
    pub source: Option<Source>,
    pub members: Vec<Member>,
}

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Member {
    /// Zero-based position among ordinary members, including duplicate names.
    pub ordinal: usize,
    pub name: String,
    pub sha256: String,
    pub source: Option<Source>,
}

impl Member {
    fn measured(ordinal: usize, name: String, data: &[u8], source: Option<Source>) -> Self {
        Self {
            ordinal,
            name,
            sha256: hex_sha256(data),
            source,
        }
    }
}

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Source {
    pub component: &'static str,
    pub basis: Basis,
    pub path: Option<String>,
    pub version: Option<String>,
    /// Upstream commit of the source used for a port, not the local implementation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_revision: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_url: Option<String>,
    pub archive_sha256: Option<&'static str>,
    pub declared_license: Option<&'static str>,
    pub notice_sha256: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Basis {
    Generated,
    DeclaredPort,
    Vendored,
    PinnedSource,
    /// Role inferred from a toolchain or SDK layout, not authenticated.
    ToolchainLayout,
    /// File digest matched a Rust distribution manifest.
    ToolchainManifest,
}

/// Measure an existing runtime cache and the selected toolchain.
/// Never installs a target, prepares a sysroot, or invokes a native compiler.
/// Missing caches leave gaps. Reject changed caches instead of attributing
/// their contents to the generator that originally populated them.
pub fn collect(probe: &Probe<'_>, target: &Target) -> Result<Inventory> {
    collect_at(probe, target, &cache::root()?, None)
}

/// As `collect`, with trusted source declarations for a prebuilt musl target.
/// This checks the installed bytes, not the authenticity of the declarations.
pub fn collect_with_rust_std(
    probe: &Probe<'_>,
    target: &Target,
    evidence: RustStdProvenance,
) -> Result<Inventory> {
    collect_at(
        probe,
        target,
        &cache::root()?,
        Some(Evidence::Std(evidence)),
    )
}

#[derive(Serialize, serde::Deserialize)]
enum Evidence {
    Std(RustStdProvenance),
    Src(RustSrcProvenance),
}

fn collect_at(
    probe: &Probe<'_>,
    target: &Target,
    root: &Path,
    evidence: Option<Evidence>,
) -> Result<Inventory> {
    let tc = probe.toolchain();
    ensure!(
        !target.triple.contains(['/', '\\', ':']),
        "invalid target triple"
    );
    let mut source_musl = false;
    let (key, glibc_floor) = match target.libc {
        Libc::Glibc(v) if !target.is_hurd() => {
            (Some(crate::glibc_key(tc, target, v)?), Some(v.to_string()))
        }
        Libc::Musl if target.triple != musl::HEXAGON => {
            // Only a matching receipt establishes a source build. No need to
            // require nightly or rust-src merely to inspect a prepared cache.
            source_musl =
                tc.target_root.is_some() || !tc.target_libdir(&target.triple).try_exists()?;
            (Some(crate::musl_key(tc, target, source_musl)), None)
        }
        Libc::Bsd(os @ crate::Bsd::FreeBsd, ..) => (
            Some(crate::bsd_key(
                target,
                &cache::hash(crate::bsd::database(os)),
            )),
            None,
        ),
        _ => (None, None),
    };
    let prebuilt_musl = target.libc == Libc::Musl && !source_musl;
    let versions = probe.versions()?;
    let evidence = match evidence {
        None if prebuilt_musl || target.triple.contains("-vega-") => {
            distribution::cached(root, target, versions.commit.as_deref())?
        }
        other => other,
    };
    let (rust_std, rust_src) = match evidence {
        None => (None, None),
        Some(Evidence::Std(dist)) if prebuilt_musl => (Some(dist), None),
        Some(Evidence::Src(dist)) if target.triple.contains("-vega-") => (None, Some(dist)),
        Some(Evidence::Std(_)) => {
            bail!("rust-std provenance requires an installed Linux musl target")
        }
        Some(Evidence::Src(_)) => bail!("rust-src provenance requires a Vega target"),
    };
    let mut report = Inventory {
        generator: VERSION,
        target: target.triple.clone(),
        glibc_floor,
        rust_release: tc.release.clone(),
        rust_commit: versions.commit.clone(),
        rustc_llvm_version: versions.llvm.clone(),
        musl_version: None,
        rust_std,
        rust_src: None,
        prepared: false,
        materials: BTreeMap::new(),
        paths: BTreeMap::new(),
        notices: BTreeMap::new(),
        gaps: BTreeSet::new(),
        gap_inputs: BTreeMap::new(),
    };
    if prebuilt_musl {
        let installed = musl::inventory::collect(probe, target)?;
        if let Some(evidence) = &report.rust_std {
            evidence.check(&installed)?;
        }
        report.musl_version = installed.musl_version;
        for (name, file) in installed.materials {
            let source = report.toolchain_source(file.role, &name);
            report
                .paths
                .insert(name.clone(), tc.target_libdir(&target.triple).join(&name));
            report.materials.insert(
                name,
                Material {
                    role: file.role,
                    sha256: file.sha256,
                    source,
                    members: vec![],
                },
            );
        }
    }
    if let Some(key) = key {
        let dir = root.join(&key);
        if verified(&dir, key)? {
            if let Some(dist) = rust_src {
                dist.check(report.rust_commit.as_deref(), &dir)?;
                ensure!(
                    dir.join("libunwind.a").is_file(),
                    "missing prepared libunwind.a"
                );
                report.rust_src = Some(dist);
            }
            let copyright = if source_musl {
                let text = fs::read_to_string(dir.join("musl.COPYRIGHT"))?;
                Some(report.notice(&text))
            } else {
                None
            };
            report.generated(target, &dir, "", copyright.as_deref())?;
            report.prepared = true;
        } else {
            report
                .gaps
                .insert("no matching prepared sysroot receipt".into());
        }
    } else if !report.installed(tc, target, root)? {
        // The NDK selects its own builtins, never the standalone cache.
        return Ok(report);
    }
    if target.libc == Libc::Musl && report.musl_version.is_none() {
        report
            .gaps
            .insert("missing or ambiguous musl version".into());
    }
    if let Some(path) = compiler_rt::cached_for_toolchain(root, target, tc) {
        let dir = path.parent().context("missing compiler-rt directory")?;
        let key = dir.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
        if verified(dir, key)? {
            let key = "compiler-rt/libcompiler_rt.a";
            report.archive(target, key, Role::CompilerRt, &fs::read(&path)?)?;
            report.paths.insert(key.into(), path);
        } else {
            report.gaps.insert(UNVERIFIED_BUILTINS.into());
        }
    } else if compiler_rt::sources(target).is_some() {
        report.gaps.insert(OPTIONAL_BUILTINS.into());
    }
    Ok(report)
}

const OPTIONAL_BUILTINS: &str = "optional compiler-rt archive not selected or cached";
const UNVERIFIED_BUILTINS: &str = "missing compiler-rt receipt";

fn verified(dir: &Path, key: String) -> Result<bool> {
    if !dir.try_exists()? {
        return Ok(false);
    }
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid cache directory");
    let Some(entry) = cache::Entry::read(dir.to_owned(), key)? else {
        return Ok(false);
    };
    entry
        .verify()
        .with_context(|| format!("checking {}", dir.display()))?;
    Ok(true)
}

impl Inventory {
    /// Record a gap that matters only if the file or archive member is linked.
    fn input_gap(&mut self, key: &str, ordinal: Option<usize>, gap: String) {
        self.gap_inputs
            .entry(gap.clone())
            .or_default()
            .insert((key.to_owned(), ordinal));
        self.gaps.insert(gap);
    }

    fn generated(
        &mut self,
        target: &Target,
        dir: &Path,
        prefix: &str,
        copyright: Option<&str>,
    ) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_str().context("non-UTF-8 sysroot filename")?;
            if name == cache::RECEIPT || name == "musl.COPYRIGHT" {
                continue;
            }
            if target.triple.contains("-vega-")
                && matches!(name, "libunwind.sources.json" | "libunwind.LICENSE")
            {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() && prefix.is_empty() && name == "lld" {
                self.generated(target, &path, "lld/", copyright)?;
                continue;
            }
            ensure!(
                kind.is_file(),
                "unexpected sysroot entry: {}",
                path.display()
            );
            let key = format!("sysroot/{prefix}{name}");
            let bytes = fs::read(&path)?;
            self.paths.insert(key.clone(), path);
            let role = match name {
                "dso_fini.o" if self.glibc_floor.is_some() => Role::DsoFini,
                "libc_nonshared.a" => Role::Nonshared,
                "libportable_personality.a" => Role::Personality,
                "libpthread.a" | "libdl.a" | "librt.a" | "libutil.a"
                    if ar::parse(&bytes)?.is_empty() =>
                {
                    Role::LinkStub
                }
                _ if name.ends_with(".so") || name.contains(".so.") => Role::LinkStub,
                _ => Role::runtime(name),
            };
            if matches!(role, Role::Nonshared | Role::Personality) {
                self.archive(target, &key, role, &bytes)?;
            } else {
                if role == Role::Libc {
                    self.musl_version = musl::inventory::archive_version(&bytes);
                }
                let mut source = self.generated_source(role, &key, copyright);
                if let Some(src) = &mut source
                    && role == Role::Unwinder
                    && dir.join("libunwind.LICENSE").try_exists()?
                {
                    src.notice_sha256 =
                        Some(self.notice(&fs::read_to_string(dir.join("libunwind.LICENSE"))?));
                }
                if source.is_none() {
                    self.input_gap(&key, None, format!("unidentified material: {key}"));
                }
                self.materials.insert(
                    key,
                    Material {
                        role,
                        sha256: hex_sha256(&bytes),
                        source,
                        members: vec![],
                    },
                );
            }
        }
        Ok(())
    }

    fn archive(&mut self, target: &Target, key: &str, role: Role, bytes: &[u8]) -> Result<()> {
        let mut members = Vec::new();
        for (ordinal, (name, data)) in ar::parse(bytes)?.into_iter().enumerate() {
            let source = self.member_source(target, role, &name);
            if source.is_none() {
                self.input_gap(
                    key,
                    Some(ordinal),
                    format!("unidentified member: {key}({name})"),
                );
            }
            members.push(Member::measured(ordinal, name, &data, source));
        }
        self.materials.insert(
            key.into(),
            Material {
                role,
                sha256: hex_sha256(bytes),
                source: None,
                members,
            },
        );
        Ok(())
    }
}
