//! Audit the DT_NEEDED graph resolved inside a staged target filesystem.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use crate::elf::Audit;
use anyhow::{Context, Result, ensure};
use cross_sysroot::Target;
use lddtree::{DependencyAnalyzer, RejectedCandidate, RejectionReason};
use serde_json::{Value, json};

pub fn print_report(path: &str, audit: &Audit, target: Option<&Target>) {
    print!("{path}:\n{audit}");
    for warning in target.map(|t| audit.warnings(t)).unwrap_or_default() {
        println!("  warning:      {warning}");
    }
}

pub fn json_report(audit: &Audit, target: Option<&Target>) -> Value {
    let mut report = audit.json();
    report["warnings"] = json!(target.map(|t| audit.warnings(t)).unwrap_or_default());
    report
}

pub fn absolute_paths(audit: &Audit) -> Vec<String> {
    let mut errors = Vec::new();
    for (tag, paths) in audit.search_paths() {
        for entry in paths.iter().filter(|p| p.starts_with('/')) {
            errors.push(format!("absolute {tag} entry: {entry}"));
        }
    }
    errors
}

#[derive(Default)]
pub struct Dependency {
    pub chain: Vec<String>,
    pub path: Option<String>,
    pub audit: Option<Audit>,
    pub errors: Vec<String>,
}

impl Dependency {
    fn child(&self, name: &str) -> Self {
        let mut chain = self.chain.clone();
        chain.push(name.to_owned());
        Self {
            chain,
            ..Self::default()
        }
    }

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

    fn reject(
        &mut self,
        candidate: &RejectedCandidate,
        target: &Target,
        deny_absolute: bool,
    ) -> Result<()> {
        self.path = candidate.target_path.clone();
        let path = self
            .path
            .as_deref()
            .unwrap_or_else(|| self.chain.last().unwrap());
        match (&candidate.reason, &candidate.path) {
            (RejectionReason::IncompatibleElf { .. }, Some(real)) => {
                // Retain target-specific diagnostics, but never follow this object's imports.
                if let Ok(child) = Audit::parse(&fs::read(real)?) {
                    self.check(&child, target, deny_absolute);
                    self.audit = Some(child);
                }
                if self.errors.is_empty() {
                    self.errors.push("incompatible ELF ABI".into());
                }
            }
            (RejectionReason::PathResolution(reason), _) => self.errors.push(reason.clone()),
            (RejectionReason::InvalidElf, _) => self
                .errors
                .push(format!("{path}: invalid or truncated ELF library")),
            (reason, _) => self
                .errors
                .push(format!("{path}: rejected ELF candidate: {reason:?}")),
        }
        Ok(())
    }

    pub fn json(&self, target: Option<&Target>) -> Value {
        let mut report = self
            .audit
            .as_ref()
            .map_or_else(|| json!({}), |audit| json_report(audit, target));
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

#[derive(Default)]
struct Graph {
    reports: Vec<Dependency>,
    names: HashMap<String, usize>,
    edges: BTreeMap<usize, Vec<(String, usize)>>,
}

impl Graph {
    fn load(&mut self, mut dep: Dependency, audit: Audit) -> usize {
        let index = self.reports.len();
        if let Some(name) = &audit.soname {
            self.names.entry(name.clone()).or_insert(index);
        }
        dep.audit = Some(audit);
        self.reports.push(dep);
        self.edges.insert(index, Vec::new());
        index
    }

    // glibc checks versions after loading the graph. Prefer the consumer's
    // actual edge: identical raw $ORIGIN names can have different providers.
    fn check_versions(&mut self) {
        let mut failures = Vec::new();
        for (parent, edges) in &self.edges {
            let dep = &self.reports[*parent];
            let consumer = dep.audit.as_ref().unwrap();
            for name in consumer.version_providers() {
                let direct = edges.iter().find(|(raw, _)| raw == name);
                if direct.is_none() && consumer.needed.iter().any(|n| n == name) {
                    continue; // Already reported a failed load.
                }
                let Some(index) = direct
                    .map(|(_, i)| *i)
                    .or_else(|| self.names.get(name).copied())
                else {
                    let mut failure = dep.child(name);
                    failure
                        .errors
                        .push(format!("no loaded provider for version needs from {name}"));
                    failures.push(failure);
                    continue;
                };
                let provider = &self.reports[index];
                let path = provider.path.as_deref().unwrap();
                let errors: Vec<_> = consumer
                    .missing_versions(name, provider.audit.as_ref().unwrap())
                    .map(|version| format!("{path}: version `{version}` not found"))
                    .collect();
                if errors.is_empty() {
                    continue;
                }
                let edge = direct.or_else(|| edges.iter().find(|(_, i)| *i == index));
                let mut failure = dep.child(edge.map_or(name, |(raw, _)| raw));
                failure.path = provider.path.clone();
                failure.errors = errors;
                failures.push(failure);
            }
        }
        for failure in failures {
            if let Some(dep) = self.reports.iter_mut().find(|d| d.chain == failure.chain) {
                dep.errors.extend(failure.errors);
            } else {
                self.reports.push(failure);
            }
        }
    }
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

    // lddtree keys the interpreter by basename, so a DT_NEEDED library can
    // hide it. The kernel opens exactly PT_INTERP, without a library search.
    pub fn check_interpreter(&self, interpreter: &str) -> Result<()> {
        ensure!(interpreter.starts_with('/'), "path must be absolute");
        let mut pending: VecDeque<_> = interpreter.split('/').map(str::to_owned).collect();
        let mut path = self.root.clone();
        let mut links = 0;
        while let Some(part) = pending.pop_front() {
            match part.as_str() {
                "" | "." => continue,
                ".." => {
                    ensure!(path != self.root, "path escapes sysroot");
                    path.pop();
                    continue;
                }
                _ if cfg!(windows) => {
                    ensure!(!part.contains(['\\', ':']), "invalid path component")
                }
                _ => {}
            }
            path.push(part);
            let meta = match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    anyhow::bail!("not found in sysroot")
                }
                result => result?,
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                ensure!(
                    meta.is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "unsupported reparse point"
                );
            }
            if meta.is_symlink() {
                links += 1;
                ensure!(links <= 40, "too many symlinks in sysroot");
                let link = fs::read_link(&path)?;
                let target = link.to_str().context("invalid symlink target")?;
                if target.starts_with('/') {
                    path.clone_from(&self.root);
                } else {
                    path.pop();
                }
                for component in target.rsplit('/') {
                    pending.push_front(component.to_owned());
                }
            } else if pending.is_empty() {
                ensure!(meta.is_file(), "not a regular file in sysroot");
                return Audit::parse(&fs::read(path)?)?.check_arch(self.target);
            } else {
                ensure!(meta.is_dir(), "not a directory in sysroot");
            }
        }
        anyhow::bail!("not a regular file in sysroot")
    }

    pub fn walk(&self, file: &Path, input: Audit, deny_absolute: bool) -> Result<Vec<Dependency>> {
        input.check_dynamic_mapping()?;
        let report = DependencyAnalyzer::new(self.root.clone())
            .strict_sysroot(true)
            .use_ld_so_conf(false)
            .analyze_with_diagnostics(file)
            .context("failed to resolve ELF dependencies")?;
        let mut graph = Graph::default();
        let canonical = file.canonicalize()?;
        let target_path = |path: &Path| {
            path.strip_prefix(&self.root).ok().map(|relative| {
                format!(
                    "/{}",
                    relative
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/")
                )
            })
        };
        let spelling = file.display().to_string();
        let root = graph.load(
            Dependency {
                chain: vec![spelling.clone()],
                path: Some(target_path(&canonical).unwrap_or(spelling)),
                ..Default::default()
            },
            input,
        );
        // On a SONAME cycle lddtree keeps the original path for external inputs.
        let mut loaded = HashMap::from([(canonical, root), (file.to_owned(), root)]);
        // lddtree repeats outgoing edges for aliases. Only the first key for
        // each file contributes children, but every incoming edge matters.
        let mut parents = HashMap::from([(None, root)]);
        for edge in &report.edges {
            let Some(&parent) = parents.get(&edge.from.as_deref()) else {
                continue;
            };
            let key = &edge.library_key;
            let lib = &report.tree.libraries[key];
            let Some(real) = &lib.realpath else {
                let mut dep = graph.reports[parent].child(&edge.needed);
                if let Some(c) = report.rejected_candidates.get(key).and_then(|v| v.last()) {
                    dep.reject(c, self.target, deny_absolute)?;
                } else {
                    dep.errors.push("not found in sysroot".into());
                }
                graph.reports.push(dep);
                continue;
            };
            let path = target_path(&lib.path);
            let index = if let Some(&index) = loaded.get(real) {
                index
            } else {
                real.strip_prefix(&self.root)
                    .context("library outside sysroot")?;
                let path = path.as_ref().context("library outside sysroot")?;
                let mut dep = graph.reports[parent].child(&edge.needed);
                dep.path = Some(path.clone());
                let child = match fs::read(real)
                    .context("cannot read library")
                    .and_then(|bytes| Audit::parse(&bytes))
                    .and_then(|child| {
                        child.check_dynamic_mapping()?;
                        Ok(child)
                    }) {
                    Err(e) => {
                        dep.errors.push(format!("{path}: {e:#}"));
                        graph.reports.push(dep);
                        continue;
                    }
                    Ok(child) => child,
                };
                dep.check(&child, self.target, deny_absolute);
                let index = graph.load(dep, child);
                parents.insert(Some(key.as_str()), index);
                loaded.insert(real.clone(), index);
                index
            };
            graph.names.entry(key.clone()).or_insert(index);
            if let Some(path) = path {
                graph.names.entry(path).or_insert(index);
            }
            graph
                .edges
                .get_mut(&parent)
                .unwrap()
                .push((edge.needed.clone(), index));
        }
        graph.check_versions();
        Ok(graph.reports.into_iter().skip(1).collect())
    }
}
