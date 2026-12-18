//! Post-process only the artifacts Cargo reported for this invocation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use cargo_portable::{Libc, Target, UNIVERSAL2, audit, macho, pe};
use serde_json::Value;

pub fn isolated_dir(root: &Path, targets: &[Target]) -> Result<PathBuf> {
    let mut specs = Vec::new();
    for target in targets {
        let spec = if target.libc == Libc::Darwin {
            format!("{}.{}", target.triple, target.macos_deployment_target())
        } else {
            target.spec()
        };
        if !spec
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            bail!("invalid deployment target for --isolated: `{spec}`");
        }
        specs.push(spec);
    }
    // Cargo takes one target directory for the entire invocation.
    specs.sort();
    let mut key = specs.join("+");
    if key.len() > 255 {
        key = cargo_portable::cross_sysroot::cache::hash(key.as_bytes());
    }
    Ok(root.join("isolated").join(key))
}

// Cargo hashes test and dependency filenames separately for each architecture.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct ArtifactKey {
    package: String,
    name: String,
    kind: String,
    test: bool,
    extension: String,
}

#[derive(Default)]
struct Slices {
    arm: Option<(PathBuf, PathBuf)>, // input and universal output
    x86: Option<PathBuf>,
}

#[derive(Default)]
pub struct Artifacts {
    darwin: BTreeMap<ArtifactKey, Slices>,
    pub files: Vec<PathBuf>,
    pub images: BTreeSet<PathBuf>,
}

impl Artifacts {
    pub fn record(&mut self, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if msg["reason"] != "compiler-artifact" {
            return;
        }
        // Build scripts and proc macros run on the host, even for a cross build.
        if msg["target"]["kind"].as_array().is_some_and(|kinds| {
            kinds
                .iter()
                .any(|k| k == "custom-build" || k == "proc-macro")
        }) {
            return;
        }
        if let Some(exe) = msg["executable"].as_str() {
            self.images.insert(exe.into());
        }
        if let Some(files) = msg["filenames"].as_array() {
            for path in files.iter().filter_map(Value::as_str).map(Path::new) {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if matches!(ext, "so" | "dylib" | "dll") {
                    self.images.insert(path.into());
                }
                if matches!(ext, "a" | "dylib") || msg["executable"].as_str() == path.to_str() {
                    self.record_slice(&msg, path, ext);
                }
                self.files.push(path.into());
            }
        }
    }

    fn record_slice(&mut self, msg: &Value, path: &Path, ext: &str) {
        let Some(dir) = path
            .ancestors()
            .skip(1)
            .find(|p| p.ends_with("aarch64-apple-darwin") || p.ends_with("x86_64-apple-darwin"))
        else {
            return;
        };
        let key = ArtifactKey {
            package: msg["package_id"].as_str().unwrap_or_default().into(),
            name: msg["target"]["name"].as_str().unwrap_or_default().into(),
            kind: msg["target"]["kind"][0].as_str().unwrap_or_default().into(),
            test: msg["profile"]["test"] == true,
            extension: ext.into(),
        };
        let slices = self.darwin.entry(key).or_default();
        if dir.ends_with("aarch64-apple-darwin") {
            let rel = path.strip_prefix(dir).expect("ancestor of artifact");
            slices.arm = Some((path.into(), dir.with_file_name(UNIVERSAL2).join(rel)));
        } else {
            slices.x86 = Some(path.into());
        }
    }

    pub fn merge_universal2(&mut self) -> Result<()> {
        for slices in std::mem::take(&mut self.darwin).into_values() {
            let (Some((arm, out)), Some(x86)) = (slices.arm, slices.x86) else {
                // Target-specific dependencies may produce only one slice.
                continue;
            };
            cargo_portable::merge_universal2_pair(&x86, &arm, &out)?;
            eprintln!("{:>12} {}", "Universal2", out.display());
            if out.extension().is_none_or(|ext| ext != "a") {
                self.images.insert(out);
            }
        }
        Ok(())
    }

    pub fn audit(self, targets: &[Target], merge: bool) -> Result<()> {
        let mut requested = targets.to_vec();
        if merge {
            let arm = targets
                .iter()
                .find(|t| t.triple == "aarch64-apple-darwin")
                .unwrap();
            requested.push(Target {
                triple: UNIVERSAL2.into(),
                ..arm.clone()
            });
        }
        if self.images.is_empty() {
            bail!("--audit: Cargo reported no executables or shared libraries");
        }
        let mut failed = 0;
        for path in self.images {
            // Cargo puts each target's outputs under <triple>/<profile>/.
            let target = path.ancestors().skip(1).find_map(|dir| {
                let name = dir.file_name()?.to_str()?;
                requested.iter().find(|t| t.triple == name)
            });
            let Some(target) = target else {
                eprintln!(
                    "cargo-portable: error: cannot determine audit target for {}",
                    path.display()
                );
                failed += 1;
                continue;
            };
            match check(&path, target) {
                Ok(()) => eprintln!("{:>12} {}: {target}: ok", "Audited", path.display()),
                Err(err) => {
                    eprintln!(
                        "cargo-portable: error: audit {}: {target}: {err:#}",
                        path.display()
                    );
                    failed += 1;
                }
            }
        }
        if failed > 0 {
            bail!("deployment audit failed for {failed} artifact(s)");
        }
        Ok(())
    }
}

fn check(path: &Path, target: &Target) -> Result<()> {
    let bytes = std::fs::read(path)?;
    match target.libc {
        Libc::Glibc(pin) => {
            let elf = audit::Audit::parse(&bytes)?;
            let exceeding = elf.check(target)?;
            for warning in elf.warnings(pin) {
                eprintln!("cargo-portable: warning: {}: {warning}", path.display());
            }
            if let Some(last) = exceeding.last() {
                let details = exceeding
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n");
                bail!(
                    "needs glibc {}, newer than {pin}, for\n{details}",
                    last.glibc
                );
            }
        }
        Libc::Darwin => {
            let errors = macho::Audit::parse(&bytes)?.errors(Some(target), false);
            if !errors.is_empty() {
                bail!("{}", errors.join("; "));
            }
        }
        Libc::Mingw | Libc::Msvc => pe::Audit::parse(&bytes)?.check(target)?,
        _ => unreachable!("checked by check_audit_target"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_linked_images_and_keeps_archives_for_merging() {
        let mut outputs = Artifacts::default();
        for line in [
            r#"{"reason":"compiler-message","executable":"ignore"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["custom-build"]},"executable":"build-script"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["proc-macro"]},"filenames":["macro.so"]}"#,
            r#"{"reason": "compiler-artifact", "filenames": ["a b/lib\"x\".a", "x.rlib", "libx.so", "x.dll", "x.dll.lib", "x.dylib"]}"#,
            r#"{"reason":"compiler-artifact","executable":"example","fresh":true}"#,
        ] {
            outputs.record(line);
        }
        assert_eq!(outputs.files[0], Path::new("a b/lib\"x\".a"));
        assert_eq!(
            outputs.images,
            ["example", "libx.so", "x.dll", "x.dylib"]
                .map(PathBuf::from)
                .into()
        );
    }
}
