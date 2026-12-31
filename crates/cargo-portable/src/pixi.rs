//! Use Pixi's locked target prefix without activating it on the host.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{Target, env_vars};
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
        match candidates.as_slice() {
            [pair] => Ok(*pair),
            [] => bail!("no matching Pixi environment for {subdir}; check pixi.toml and --pixi"),
            _ => bail!(
                "multiple Pixi matches for {subdir}; select a dedicated environment with --pixi=<name>"
            ),
        }
    }
}

pub(crate) fn install(
    target: &Target,
    cargo_manifest: Option<&Path>,
    requested: Option<&str>,
) -> Result<PathBuf> {
    let subdir = match target.triple.as_str() {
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
        triple => bail!("no --pixi platform for {triple}; use --native-prefix"),
    };
    let start = std::path::absolute(cargo_manifest.unwrap_or(Path::new(".")))?;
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
