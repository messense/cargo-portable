//! Post-process only the artifacts Cargo reported for this invocation.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use cargo_portable::{Libc, Target, UNIVERSAL2};
use serde_json::Value;

fn deployment_spec(target: &Target) -> String {
    if target.libc == Libc::Darwin {
        format!("{}.{}", target.triple, target.macos_deployment_target())
    } else {
        target.spec()
    }
}

/// Cargo tracks the install profile and bare triple, but not our deployment
/// pin. Inherit the requested profile under a pin-specific name so Cargo can
/// still skip identical installs and protect binaries owned by other crates.
pub fn install_profile(args: &mut Vec<OsString>, targets: &[Target]) {
    let [target] = targets else { return };
    let spec = deployment_spec(target);
    let flags = args.iter().take_while(|a| *a != "--");
    if spec == target.triple
        || crate::cli::cargo_flag_value(args, "--path").is_some()
        || flags.clone().any(|a| a == "--list" || a == "--no-track")
    {
        return;
    }
    let (remove, parent) = if let Some(i) = flags.clone().position(|a| a == "--debug") {
        (i..i + 1, "dev")
    } else if let Some((i, arg)) = flags
        .enumerate()
        .find(|(_, a)| *a == "--profile" || a.as_encoded_bytes().starts_with(b"--profile="))
    {
        let Some(name) = crate::cli::cargo_flag_value(args, "--profile").and_then(|s| s.to_str())
        else {
            return;
        };
        let count = if arg == "--profile" { 2 } else { 1 };
        (i..i + count, name)
    } else {
        (0..0, "release")
    };
    let key = cross_sysroot::cache::hash(format!("{spec}:{parent}").as_bytes());
    let profile = format!("portable-{key}");
    let config = format!(
        "--config=profile.{profile}.inherits={}",
        Value::from(parent)
    );
    args.splice(
        remove,
        [format!("--profile={profile}").into(), config.into()],
    );
}

pub fn isolated_dir(root: &Path, targets: &[Target]) -> Result<PathBuf> {
    let mut specs = Vec::new();
    for target in targets {
        let spec = deployment_spec(target);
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
    /// Output directories for each requested triple.
    outputs: Vec<(PathBuf, String)>,
    darwin: BTreeMap<ArtifactKey, Slices>,
    pub files: Vec<PathBuf>,
    /// Linked images and the triples they were built for.
    pub images: BTreeMap<PathBuf, String>,
    pub fresh: BTreeSet<PathBuf>,
}

impl Artifacts {
    /// Collect outputs under `<dir>/<triple>` for Cargo's target and build
    /// directories. Host dependencies of build scripts omit the triple, but
    /// `dir` itself or one of its parents can have the same name.
    pub fn new<'a>(dirs: &[PathBuf], triples: impl IntoIterator<Item = &'a str>) -> Self {
        let outputs = triples
            .into_iter()
            .flat_map(|t| dirs.iter().map(move |dir| (dir.join(t), t.to_owned())))
            .collect();
        Self {
            outputs,
            ..Self::default()
        }
    }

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
        let image = |outputs: &mut Self, path: &Path| {
            let Some((_, triple)) = outputs.output(path) else {
                return;
            };
            let triple = triple.clone();
            outputs.images.insert(path.into(), triple);
            if msg["fresh"] == true {
                outputs.fresh.insert(path.into());
            }
        };
        if let Some(exe) = msg["executable"].as_str() {
            image(self, Path::new(exe));
        }
        if let Some(files) = msg["filenames"].as_array() {
            for path in files.iter().filter_map(Value::as_str).map(Path::new) {
                if self.output(path).is_none() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if matches!(ext, "so" | "dylib" | "dll") {
                    image(self, path);
                }
                if matches!(ext, "a" | "dylib") || msg["executable"].as_str() == path.to_str() {
                    self.record_slice(&msg, path, ext);
                }
                self.files.push(path.into());
            }
        }
    }

    fn output(&self, path: &Path) -> Option<&(PathBuf, String)> {
        self.outputs.iter().find(|(dir, _)| path.starts_with(dir))
    }

    fn record_slice(&mut self, msg: &Value, path: &Path, ext: &str) {
        let Some((dir, triple)) = self.output(path) else {
            return;
        };
        let arm = match triple.as_str() {
            "aarch64-apple-darwin" => {
                let rel = path
                    .strip_prefix(dir)
                    .expect("artifact in output directory");
                Some(dir.with_file_name(UNIVERSAL2).join(rel))
            }
            "x86_64-apple-darwin" => None,
            _ => return,
        };
        let key = ArtifactKey {
            package: msg["package_id"].as_str().unwrap_or_default().into(),
            name: msg["target"]["name"].as_str().unwrap_or_default().into(),
            kind: msg["target"]["kind"][0].as_str().unwrap_or_default().into(),
            test: msg["profile"]["test"] == true,
            extension: ext.into(),
        };
        let slices = self.darwin.entry(key).or_default();
        if let Some(universal) = arm {
            slices.arm = Some((path.into(), universal));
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
                self.images.insert(out, UNIVERSAL2.into());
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
        let mut audited = false;
        let mut failed = 0;
        for (path, triple) in self.images {
            let Some(target) = requested.iter().find(|t| t.triple == triple) else {
                continue;
            };
            audited = true;
            match crate::commands::audit::check_build(&path, target) {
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
        if !audited {
            bail!(
                "--audit: Cargo reported no executables or shared libraries for the requested targets"
            );
        }
        if failed > 0 {
            bail!("deployment audit failed for {failed} artifact(s)");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_profile_tracks_deployment_and_preserves_cargo_options() {
        let adjust = |spec: &str, flags: &[&str]| {
            let mut args = flags.iter().map(OsString::from).collect();
            install_profile(&mut args, &[Target::parse(spec).unwrap()]);
            args
        };
        let mac = "aarch64-apple-darwin.11.0";
        let default = adjust(mac, &["pkg"]);
        assert!(
            default[1]
                .to_str()
                .unwrap()
                .ends_with("inherits=\"release\"")
        );
        assert_ne!(default[0], adjust("aarch64-apple-darwin.13.0", &["pkg"])[0]);
        let debug = adjust(mac, &["--debug", "--force", "pkg"]);
        assert_ne!(default[0], debug[0]);
        assert_eq!(debug[0], adjust(mac, &["--profile=dev"])[0]);
        assert_eq!(&debug[2..], ["--force", "pkg"]);
        assert_eq!(
            adjust(mac, &["--profile", "fast"]),
            adjust(mac, &["--profile=fast"])
        );
        assert_eq!(adjust(mac, &["--path", "."]), ["--path", "."]);
        assert_eq!(adjust("wasm32-wasip1", &["pkg"]), ["pkg"]);
    }

    #[test]
    fn target_validation_ignores_host_dependency_libraries() {
        let root = Path::new("aarch64-apple-ios/repo");
        let mut outputs = Artifacts::new(
            &[root.join("out"), root.join("build")],
            ["aarch64-apple-ios"],
        );
        outputs.record(r#"{"reason":"compiler-artifact","filenames":["aarch64-apple-ios/repo/out/debug/deps/libhost.so","aarch64-apple-ios/repo/out/debug/deps/libhost.a"]}"#);
        outputs.record(r#"{"reason":"compiler-artifact","filenames":["aarch64-apple-ios/repo/out/aarch64-apple-ios/debug/libapp.a","aarch64-apple-ios/repo/build/aarch64-apple-ios/debug/deps/libapp.dylib"]}"#);
        let archive = root.join("out/aarch64-apple-ios/debug/libapp.a");
        let image = root.join("build/aarch64-apple-ios/debug/deps/libapp.dylib");
        assert_eq!(outputs.files, [archive, image.clone()]);
        assert!(outputs.images.keys().eq([&image]));
    }

    #[test]
    fn selects_linked_images_and_keeps_archives_for_merging() {
        let mut outputs = Artifacts::new(&["".into()], ["t"]);
        for line in [
            r#"{"reason":"compiler-message","executable":"ignore"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["custom-build"]},"executable":"build-script"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["proc-macro"]},"filenames":["macro.so"]}"#,
            r#"{"reason": "compiler-artifact", "filenames": ["t/a b/lib\"x\".a", "t/x.rlib", "t/libx.so", "t/x.dll", "t/x.dll.lib", "t/x.dylib"]}"#,
            r#"{"reason":"compiler-artifact","executable":"t/example","fresh":true}"#,
        ] {
            outputs.record(line);
        }
        assert_eq!(outputs.files[0], Path::new("t/a b/lib\"x\".a"));
        assert!(
            outputs
                .images
                .keys()
                .eq(["t/example", "t/libx.so", "t/x.dll", "t/x.dylib"].map(Path::new))
        );
    }
}
