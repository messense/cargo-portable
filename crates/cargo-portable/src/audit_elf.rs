//! Audit the DT_NEEDED graph resolved inside a staged target filesystem.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Target, audit::Audit};
use lddtree::{DependencyAnalyzer, RejectionReason};
use serde_json::{Value, json};

pub fn print_report(path: &str, audit: &Audit, target: Option<&Target>) {
    print!("{path}:\n{audit}");
    if let Some(pin) = target.and_then(Target::glibc) {
        for warning in audit.warnings(pin) {
            println!("  warning:      {warning}");
        }
    }
}

pub fn json_report(audit: &Audit, target: Option<&Target>) -> Value {
    let mut report = audit.json();
    let warnings: Vec<_> = target
        .and_then(Target::glibc)
        .into_iter()
        .flat_map(|pin| audit.warnings(pin))
        .collect();
    report["warnings"] = json!(warnings);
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
