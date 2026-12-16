//! Resolve DT_NEEDED in a staged target filesystem, without invoking a loader.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{Target, audit::Audit};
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
    defaults: Vec<String>,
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
        let arch = match target.arch() {
            "i586" | "i686" => "i386",
            "armv5te" | "armv7" | "thumbv7neon" => "arm",
            "riscv64gc" => "riscv64",
            other => other,
        };
        let abi = target.triple.rsplit('-').next().unwrap();
        let tuple = format!("{arch}-linux-{abi}");
        let mut defaults = vec![format!("/lib/{tuple}"), format!("/usr/lib/{tuple}")];
        if !matches!(arch, "arm" | "i386") {
            defaults.extend(["/lib64".into(), "/usr/lib64".into()]);
        }
        defaults.extend(["/lib".into(), "/usr/lib".into()]);
        Ok(Self {
            root,
            target,
            defaults,
        })
    }

    pub fn walk(&self, file: &Path, audit: &Audit, deny_absolute: bool) -> Vec<Dependency> {
        let mut loaded = HashSet::new();
        let mut names = HashSet::new();
        let mut reports: Vec<Dependency> = Vec::new();
        let mut queue = VecDeque::new();
        let input = file.canonicalize().ok();
        let staged = input.as_ref().and_then(|p| p.strip_prefix(&self.root).ok());
        let path = staged.map(|p| {
            format!(
                "/{}",
                p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")
            )
        });
        loaded.extend(input);
        queue.push_back((None::<usize>, Vec::<String>::new()));
        let root_chain = vec![file.display().to_string()];

        // Breadth-first, like the loader: the first load fixes the search
        // context for a shared dependency, even when another edge is cyclic.
        while let Some((index, inherited)) = queue.pop_front() {
            let (parent, path, chain) = match index {
                None => (audit, path.as_deref(), &root_chain),
                Some(i) => {
                    let dep = &reports[i];
                    (dep.audit.as_ref().unwrap(), dep.path.as_deref(), &dep.chain)
                }
            };
            let origin = path.and_then(|p| {
                p.rsplit_once('/')
                    .map(|(dir, _)| if dir.is_empty() { "/" } else { dir })
            });
            let expand = |entries: &[String]| {
                entries
                    .iter()
                    .filter_map(|s| expand_path(s, origin))
                    .collect::<Vec<_>>()
            };
            let (search, inherited) = if parent.runpath.is_empty() {
                let mut dirs = expand(&parent.rpath);
                dirs.extend(inherited);
                (dirs.clone(), dirs)
            } else {
                (expand(&parent.runpath), inherited)
            };
            let mut children = Vec::new();
            for name in &parent.needed {
                if !name.contains('/') && names.contains(name) {
                    continue;
                }
                let mut dep = Dependency {
                    chain: chain.clone(),
                    path: None,
                    audit: None,
                    errors: Vec::new(),
                };
                dep.chain.push(name.clone());
                let (path, real) = match self.find(name, origin, &search) {
                    Ok(found) => found,
                    Err(e) => {
                        dep.errors.push(format!("{e:#}"));
                        children.push(dep);
                        continue;
                    }
                };
                names.insert(name.clone());
                if !loaded.insert(real.clone()) {
                    continue;
                }
                match fs::read(real)
                    .context("cannot read library")
                    .and_then(|bytes| Audit::parse(&bytes))
                {
                    Err(e) => dep.errors.push(format!("{path}: {e:#}")),
                    Ok(child) => {
                        if child.is_64 != audit.is_64 {
                            dep.errors.push("ELF class differs from input".into());
                        }
                        dep.check(&child, self.target, deny_absolute);
                        dep.audit = Some(child);
                        queue.push_back((Some(reports.len() + children.len()), inherited.clone()));
                    }
                }
                dep.path = Some(path);
                children.push(dep);
            }
            reports.extend(children);
        }
        reports
    }

    fn find(
        &self,
        name: &str,
        origin: Option<&str>,
        search: &[String],
    ) -> Result<(String, PathBuf)> {
        if name.contains('/') {
            let path =
                expand_path(name, origin).context("cannot resolve relative DT_NEEDED path")?;
            if let Some(real) = self.resolve(&path)? {
                return Ok((path, real));
            }
        } else {
            for dir in search.iter().chain(&self.defaults) {
                let path = format!("{dir}/{name}");
                if let Some(real) = self.resolve(&path)? {
                    return Ok((path, real));
                }
            }
        }
        bail!("not found in sysroot")
    }

    // Follow links one component at a time. Host canonicalize would interpret
    // absolute link targets against the host root before we could check them.
    fn resolve(&self, path: &str) -> Result<Option<PathBuf>> {
        let mut pending: VecDeque<_> = path.split('/').map(str::to_owned).collect();
        let mut real = self.root.clone();
        let mut links = 0;
        while let Some(part) = pending.pop_front() {
            match part.as_str() {
                "" | "." => continue,
                ".." => {
                    if real != self.root {
                        real.pop();
                    }
                    continue;
                }
                _ => {}
            }
            ensure!(
                !cfg!(windows) || !part.contains(['\\', ':']),
                "invalid target path: {path}"
            );
            real.push(part);
            let meta = match fs::symlink_metadata(&real) {
                Ok(meta) => meta,
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    return Ok(None);
                }
                Err(e) => return Err(e).context(path.to_owned()),
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                // Directory junctions can redirect a later component to a host drive.
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                ensure!(
                    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "unsupported Windows reparse point in {path}"
                );
            }
            if meta.is_symlink() {
                links += 1;
                ensure!(links <= 40, "too many symlinks resolving {path}");
                let link = fs::read_link(&real)?;
                let link = link.to_str().context("non-UTF-8 symlink")?;
                if link.starts_with('/') {
                    real.clone_from(&self.root);
                } else {
                    real.pop();
                }
                for component in link.rsplit('/') {
                    pending.push_front(component.to_owned());
                }
            } else if meta.is_file() && pending.is_empty() {
                return Ok(Some(real));
            } else if !meta.is_dir() {
                return Ok(None);
            }
        }
        Ok(None)
    }
}

fn expand_path(entry: &str, origin: Option<&str>) -> Option<String> {
    let path = if entry.contains("$ORIGIN") || entry.contains("${ORIGIN}") {
        entry
            .replace("${ORIGIN}", origin?)
            .replace("$ORIGIN", origin?)
    } else {
        entry.to_owned()
    };
    path.starts_with('/').then_some(path)
}
