//! Use Pixi's locked target prefix without activating it on the host.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{Target, env_vars, native_lib_dirs};
use serde::Deserialize;

#[derive(Deserialize)]
struct Info {
    environments_info: Vec<Environment>,
}

#[derive(Deserialize)]
struct Environment {
    name: String,
    prefix: PathBuf,
    platforms: Vec<Platform>,
    selected_platform: Option<Platform>,
    selected_platform_source: Option<String>,
}

#[derive(Deserialize)]
struct Platform {
    name: String,
    subdir: String,
}

impl Info {
    fn select(&self, subdir: &str, requested: Option<&str>) -> Result<(&Environment, &Platform)> {
        let mut candidates = Vec::new();
        for env in &self.environments_info {
            if requested.is_some_and(|name| name != env.name) {
                continue;
            }
            for platform in &env.platforms {
                if platform.subdir == subdir {
                    candidates.push((env, platform));
                }
            }
        }
        // Prefer a dedicated environment over a shared host/default prefix.
        if candidates.iter().any(|(env, _)| env.platforms.len() == 1) {
            candidates.retain(|(env, _)| env.platforms.len() == 1);
        }
        if candidates.iter().any(|(env, p)| env.name == p.name) {
            candidates.retain(|(env, p)| env.name == p.name);
        }
        let (env, platform) = match candidates.as_slice() {
            [pair] => *pair,
            [] => bail!("no matching Pixi environment for {subdir}; check pixi.toml and --pixi"),
            _ => bail!(
                "multiple Pixi matches for {subdir}; select a dedicated environment with --pixi=<name>"
            ),
        };
        if env.selected_platform_source.as_deref() == Some("installed")
            && let Some(current) = &env.selected_platform
            && current.name != platform.name
        {
            bail!(
                "Pixi environment `{}` already contains {}; use a separate environment for {}",
                env.name,
                current.name,
                platform.name
            );
        }
        Ok((env, platform))
    }
}

pub(crate) fn subdir(targets: &[Target]) -> Result<&'static str> {
    let [target] = targets else {
        bail!("--pixi requires one supported Linux glibc target");
    };
    Ok(match target.triple.as_str() {
        "x86_64-unknown-linux-gnu" => "linux-64",
        "i686-unknown-linux-gnu" => "linux-32",
        "aarch64-unknown-linux-gnu" => "linux-aarch64",
        "arm-unknown-linux-gnueabi" => "linux-armv6l",
        "armv7-unknown-linux-gnueabihf" => "linux-armv7l",
        "powerpc-unknown-linux-gnu" => "linux-ppc",
        "powerpc64-unknown-linux-gnu" => "linux-ppc64",
        "powerpc64le-unknown-linux-gnu" => "linux-ppc64le",
        "riscv32gc-unknown-linux-gnu" => "linux-riscv32",
        "riscv64gc-unknown-linux-gnu" => "linux-riscv64",
        "s390x-unknown-linux-gnu" => "linux-s390x",
        "loongarch64-unknown-linux-gnu" => "linux-loongarch64",
        triple => {
            bail!("--pixi requires one supported Linux glibc target; no Pixi platform for {triple}")
        }
    })
}

pub(crate) fn install(
    subdir: &str,
    cargo_manifest: Option<&Path>,
    requested: Option<&str>,
) -> Result<PathBuf> {
    let dir = cargo_manifest
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let start = dir
        .canonicalize()
        .with_context(|| format!("cannot resolve manifest directory {}", dir.display()))?;
    let manifest = start
        .ancestors()
        .map(|dir| dir.join("pixi.toml"))
        .find(|path| path.is_file())
        .with_context(|| format!("--pixi found no pixi.toml at or above {}", start.display()))?;
    ensure!(
        manifest.with_file_name("pixi.lock").is_file(),
        "--pixi requires pixi.lock next to {}; run `pixi lock` first",
        manifest.display()
    );
    let pixi = |action: &str| {
        let mut cmd =
            Command::new(std::env::var_os(env_vars::PIXI_EXE).unwrap_or_else(|| "pixi".into()));
        cmd.arg(action).arg("--manifest-path").arg(&manifest);
        if env_vars::is_offline() {
            cmd.env(env_vars::PIXI_OFFLINE, "true");
        }
        cmd
    };
    let output = pixi("info")
        .arg("--json")
        .stderr(Stdio::inherit())
        .output()
        .context("--pixi requires Pixi 0.87 or later on PATH")?;
    ensure!(
        output.status.success(),
        "pixi info failed for {}",
        manifest.display()
    );
    let info: Info = serde_json::from_slice(&output.stdout)
        .context("expected `pixi info --json` from Pixi 0.87 or later")?;
    let (env, platform) = info.select(subdir, requested)?;
    let status = pixi("install")
        .args([
            "--locked",
            "--environment",
            &env.name,
            "--platform",
            &platform.name,
        ])
        // Keep Cargo's JSON stream and the guest's stdout clean.
        .stdout(Stdio::null())
        .status()
        .context("running pixi install")?;
    ensure!(
        status.success(),
        "pixi install --locked failed for {} ({subdir})",
        env.name
    );
    Ok(env.prefix.clone())
}

// A platform's virtual __glibc constraint does not install a runtime. Only
// consider the actual Conda package in the environment Pixi just installed.
pub(crate) fn sysroot(prefix: &Path, subdir: &str, target: &Target) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Record {
        name: String,
        version: String,
        files: Vec<PathBuf>,
    }

    let name = format!("sysroot_{subdir}");
    let version = target.glibc()?;
    let loader = cross_sysroot::glibc::ldso(target)
        .ok()?
        .trim_start_matches('/');
    let records = std::fs::read_dir(prefix.join("conda-meta")).ok()?;
    let package = format!("{name}-");
    let entry = records.flatten().find(|entry| {
        let filename = entry.file_name();
        let filename = filename.to_string_lossy();
        filename.starts_with(&package) && filename.ends_with(".json")
    })?;
    let record: Record = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
    if record.name != name || record.version.parse().ok() != Some(version) {
        return None;
    }
    // Use the package's own triplet (e.g. riscv64, not Rust's riscv64gc).
    let root = record.files.iter().find_map(|file| {
        let mut components = file.components();
        let std::path::Component::Normal(triplet) = components.next()? else {
            return None;
        };
        let rest = components.as_path().strip_prefix("sysroot").ok()?;
        (rest == Path::new("lib64/libc.so.6") || rest == Path::new("lib/libc.so.6"))
            .then(|| prefix.join(triplet).join("sysroot"))
    })?;
    (root.join(loader).is_file()
        && native_lib_dirs(Some(&root)).any(|dir| dir.join("libc.so.6").is_file())
        && native_lib_dirs(Some(&root))
            .chain(native_lib_dirs(Some(prefix)))
            .any(|dir| dir.join("libgcc_s.so.1").is_file()))
    .then_some(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_prefers_dedicated_then_named_and_protects_installed_platform() {
        let mut info: Info = serde_json::from_str(r#"{"environments_info":[
            {"name":"default","prefix":"shared","platforms":[{"name":"host","subdir":"linux-64"},{"name":"arm64","subdir":"linux-aarch64"}],"selected_platform_source":"installed","selected_platform":{"name":"host","subdir":"linux-64"}},
            {"name":"deps","prefix":"libs","platforms":[{"name":"arm64","subdir":"linux-aarch64"}]},
            {"name":"arm64","prefix":"target","platforms":[{"name":"arm64","subdir":"linux-aarch64"}]}
        ]}"#).unwrap();
        let arm = "linux-aarch64";
        assert_eq!(info.select(arm, None).unwrap().0.name, "arm64");
        assert_eq!(info.select(arm, Some("deps")).unwrap().0.name, "deps");
        assert!(info.select(arm, Some("default")).is_err());
        assert!(info.select("linux-64", Some("default")).is_ok());
        info.environments_info[0].selected_platform_source = Some("host_match".into());
        assert!(info.select(arm, Some("default")).is_ok());
        info.environments_info[2].name = "other".into();
        assert!(info.select(arm, None).is_err());
        info.environments_info.pop();
        assert_eq!(info.select(arm, None).unwrap().0.name, "deps");
    }
}
