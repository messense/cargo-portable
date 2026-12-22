//! `cargo portable build` for Apple platforms: Rust staticlib
//! builds need neither Darwin linker wrappers nor a macOS sysroot.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Toolchain, apple};

use super::cargo;
use crate::cargo_config::CargoConfig;
use crate::cli::{BuildOptions, cargo_flag_value};

pub(crate) const SDK_HINT: &str = "native dependencies using Apple headers or xcrun and final links need the matching Xcode SDK; cargo-portable only builds Rust staticlib archives for this target";

// Do not try to resolve Cargo's package selection. Only inspect a local
// manifest when its library is selected unambiguously. Cargo still diagnoses
// invalid manifests and the artifact check below handles workspace builds.
fn preflight(args: &[OsString], manifest: Option<&Path>) -> Result<()> {
    let flags = args
        .iter()
        .take_while(|a| *a != "--")
        .filter_map(|a| a.to_str());
    let other_targets = flags.clone().any(|a| {
        a == "--all-targets"
            || a.starts_with("--example")
            || a.starts_with("--test")
            || a.starts_with("--bench")
    });
    let lib = flags.clone().any(|a| a == "--lib");
    let bins_only = !other_targets && !lib && flags.clone().any(|a| a == "--bins");
    ensure!(
        !bins_only && cargo_flag_value(args, "--bin").is_none(),
        "binary targets are unsupported; use --lib with [lib] crate-type = [\"staticlib\"]; {SDK_HINT}"
    );
    if other_targets
        || flags.clone().any(|a| {
            a.starts_with("-p")
                || a.starts_with("--package")
                || matches!(a, "--workspace" | "--all")
        })
    {
        return Ok(());
    }
    let path = manifest.unwrap_or_else(|| Path::new("Cargo.toml"));
    let Some(doc) = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str::<toml::Value>(&s).ok())
    else {
        return Ok(());
    };
    let Some(package) = doc.get("package") else {
        return Ok(());
    };
    if doc
        .get("workspace")
        .and_then(|w| w.get("default-members"))
        .is_some()
    {
        return Ok(());
    }
    // Explicit [[bin]] entries can have required-features; leave those to Cargo.
    if !lib
        && doc.get("bin").is_none()
        && package.get("autobins").and_then(toml::Value::as_bool) != Some(false)
        && path.with_file_name("src").join("main.rs").is_file()
    {
        anyhow::bail!(
            "the default binary src/main.rs is unsupported; use --lib with [lib] crate-type = [\"staticlib\"]; {SDK_HINT}"
        );
    }
    if let Some(types) = doc
        .get("lib")
        .and_then(|l| l.get("crate-type"))
        .and_then(toml::Value::as_array)
        && let Some(kind) = types
            .iter()
            .filter_map(toml::Value::as_str)
            .find(|k| matches!(*k, "cdylib" | "dylib"))
    {
        anyhow::bail!(
            "unsupported [lib] crate-type `{kind}` in {}; use crate-type = [\"staticlib\"]; {SDK_HINT}",
            path.display()
        );
    }
    Ok(())
}

pub(crate) fn build(
    target: &apple::Target,
    options: BuildOptions,
    args: &[OsString],
    format: Option<&str>,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let manifest = cargo_flag_value(args, "--manifest-path").map(Path::new);
    preflight(args, manifest)?;
    let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
    let triple = target.platform.triple;
    tc.prepare_std(triple)?;
    let dir = options.target_dir.as_deref();
    let (root, _) = cargo::cargo_dirs(&tc, None, manifest, false, dir, args)?;
    let mut cmd = Command::new(cargo::cargo());
    cmd.args(["build", "--target", triple])
        .env(target.platform.deployment_env, target.version.to_string());
    // Cargo does not fingerprint changes to the deployment environment variable.
    let key = target.to_string();
    let build_dir = if options.isolated {
        let dir = root.join("isolated").join(key);
        cmd.arg("--target-dir").arg(&dir);
        dir
    } else {
        root.join(key)
    };
    cargo::capture_artifacts(&mut cmd, format, "Apple archive validation")?;
    cargo::build_dir_args(&mut cmd, &build_dir, args)?;
    let (status, mut artifacts) = cargo::run_with_artifacts(cmd, format.is_some())?;
    if !status.success() {
        eprintln!("cargo-portable: note: {SDK_HINT}");
        return Ok(cargo_portable::child_exit_code(status.code()));
    }
    let target_dir = if options.isolated {
        &build_dir
    } else {
        root.parent()
            .expect("wrapper root under Cargo target directory")
    };
    artifacts.retain_target(triple, target_dir, &build_dir);
    ensure!(artifacts.images.is_empty(), "{SDK_HINT}");
    let mut found = false;
    for path in artifacts
        .files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "a"))
    {
        apple::Archive::parse(&std::fs::read(path)?)
            .and_then(|archive| archive.check(target, true))
            .with_context(|| format!("invalid {triple} archive {}", path.display()))?;
        if options.audit {
            eprintln!("{:>12} {}: {target}: ok", "Audited", path.display());
        }
        found = true;
    }
    ensure!(
        found,
        "no {} static library produced; set [lib] crate-type = [\"staticlib\"] in Cargo.toml",
        target.platform.name
    );
    Ok(ExitCode::SUCCESS)
}
