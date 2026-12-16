//! Audit the DT_NEEDED graph resolved inside a staged target filesystem.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Target, audit::Audit};
use lddtree::{DependencyAnalyzer, RejectionReason};
use serde_json::{Value, json};

pub fn absolute_paths(audit: &Audit) -> Vec<String> {
    let mut errors = Vec::new();
    for (tag, paths) in audit.search_paths() {
        for entry in paths.iter().filter(|p| p.starts_with('/')) {
            errors.push(format!("absolute {tag} entry: {entry}"));
        }
    }
    errors
}

pub struct Dependency {
    pub chain: Vec<String>,
    pub path: Option<String>,
    pub audit: Option<Audit>,
    pub errors: Vec<String>,
}

impl Dependency {
    fn check(&mut self, child: &Audit, target: &Target, deny_absolute: bool) {
        if deny_absolute {
            self.errors.extend(absolute_paths(child));
        }
        match child.check(target) {
            Err(e) => self.errors.push(e.to_string()),
            Ok(exceeding) => {
                for req in exceeding {
                    self.errors
                        .push(format!("needs a newer glibc than {target}: {req}"));
                }
            }
        }
    }

    pub fn json(&self) -> Value {
        let mut report = self.audit.as_ref().map_or_else(|| json!({}), Audit::json);
        report["chain"] = json!(self.chain);
        report["path"] = json!(self.path);
        report["ok"] = json!(self.errors.is_empty());
        report["errors"] = json!(self.errors);
        report
    }
}

pub struct Resolver<'a> {
    root: PathBuf,
    target: &'a Target,
}

impl<'a> Resolver<'a> {
    pub fn new(root: &Path, target: &'a Target) -> Result<Self> {
        let root = root
            .canonicalize()
            .with_context(|| format!("invalid sysroot {}", root.display()))?;
        ensure!(
            root.is_dir(),
            "sysroot {} is not a directory",
            root.display()
        );
        Ok(Self { root, target })
    }

    pub fn walk(&self, file: &Path, deny_absolute: bool) -> Result<Vec<Dependency>> {
        let report = DependencyAnalyzer::new(self.root.clone())
            .strict_sysroot(true)
            .use_ld_so_conf(false)
            .analyze_with_diagnostics(file)
            .context("failed to resolve ELF dependencies")?;
        let mut reports = Vec::new();
        let mut chains: HashMap<&str, Vec<String>> = HashMap::new();
        let mut loaded = HashSet::new();
        loaded.insert(file.canonicalize()?);

        // Edges arrive breadth-first and retain the original DT_NEEDED names.
        // The interpreter alone isn't a dependency, even if present in libraries.
        for edge in &report.edges {
            let key = edge.library_key.as_str();
            if chains.contains_key(key) {
                continue;
            }
            let mut chain = match edge.from.as_deref() {
                Some(parent) => chains[parent].clone(),
                None => vec![file.display().to_string()],
            };
            chain.push(edge.needed.clone());
            chains.insert(key, chain.clone());
            let lib = &report.tree.libraries[key];
            let mut dep = Dependency {
                chain,
                path: None,
                audit: None,
                errors: Vec::new(),
            };
            // Only open resolved paths. Library::path may be an absolute target
            // symlink or the raw name of a missing dependency.
            let real = if let Some(real) = &lib.realpath {
                if !loaded.insert(real.clone()) {
                    continue;
                }
                real
            } else if let Some(candidate) =
                report.rejected_candidates.get(key).and_then(|c| c.first())
            {
                // Keep the rejected ELF's metadata and target-specific diagnostic.
                if let (
                    Some(path),
                    RejectionReason::IncompatibleElf { .. } | RejectionReason::InvalidElf,
                ) = (&candidate.path, &candidate.reason)
                {
                    path
                } else {
                    dep.errors.push(match &candidate.reason {
                        RejectionReason::PathResolution(reason) => reason.clone(),
                        other => format!("rejected ELF candidate: {other:?}"),
                    });
                    reports.push(dep);
                    continue;
                }
            } else {
                dep.errors.push("not found in sysroot".into());
                reports.push(dep);
                continue;
            };
            let relative = real
                .strip_prefix(&self.root)
                .context("library outside sysroot")?;
            let display = lib.path.strip_prefix(&self.root).unwrap_or(relative);
            let path = format!(
                "/{}",
                display
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/")
            );
            match fs::read(real)
                .context("cannot read library")
                .and_then(|bytes| Audit::parse(&bytes))
            {
                Err(e) => dep.errors.push(format!("{path}: {e:#}")),
                Ok(child) => {
                    dep.check(&child, self.target, deny_absolute);
                    if !lib.found() && dep.errors.is_empty() {
                        dep.errors.push("incompatible ELF ABI".into());
                    }
                    dep.audit = Some(child);
                }
            }
            dep.path = Some(path);
            reports.push(dep);
        }
        Ok(reports)
    }
}
